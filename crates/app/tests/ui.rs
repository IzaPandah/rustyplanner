//! Prova l'interfaccia vera in una finestra in memoria: clic, tasti e trascinamenti
//! passano dagli stessi eventi del mouse. Le immagini finiscono in PLANNER_SHOTS.
use i_slint_backend_testing::ElementHandle;
use planner_app::{Main, Prefs, Theme};
use planner_core::*;
use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
use slint::platform::{EventLoopProxy, Key, Platform, PointerEventButton as B, WindowAdapter, WindowEvent as E};
use slint::{ComponentHandle, EventLoopError, LogicalPosition, Model, PlatformError, Rgb8Pixel, SharedString};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

type Job = Box<dyn FnOnce() + Send>;
struct Proxy(Sender<Job>);
impl EventLoopProxy for Proxy {
    fn quit_event_loop(&self) -> Result<(), EventLoopError> {
        Ok(())
    }
    fn invoke_from_event_loop(&self, j: Job) -> Result<(), EventLoopError> {
        self.0.send(j).map_err(|_| EventLoopError::EventLoopTerminated)
    }
}
struct Fake(Rc<MinimalSoftwareWindow>, Sender<Job>);
impl Platform for Fake {
    fn create_window_adapter(&self) -> Result<Rc<dyn slint::platform::WindowAdapter>, PlatformError> {
        Ok(self.0.clone())
    }
    fn new_event_loop_proxy(&self) -> Option<Box<dyn EventLoopProxy>> {
        Some(Box::new(Proxy(self.1.clone())))
    }
}

struct T {
    ui: Main,
    w: Rc<MinimalSoftwareWindow>,
    jobs: Receiver<Job>,
    size: (u32, u32),
    scale: f32,
    buf: Vec<Rgb8Pixel>,
}

impl T {
    fn pump(&mut self, ms: u64) {
        let t = Instant::now();
        loop {
            while let Ok(j) = self.jobs.try_recv() {
                j();
            }
            slint::platform::update_timers_and_animations();
            self.draw();
            if t.elapsed() >= Duration::from_millis(ms) {
                return;
            }
            std::thread::sleep(Duration::from_millis(4));
        }
    }
    fn draw(&mut self) -> bool {
        let (buf, w) = (&mut self.buf, self.size.0 as usize);
        self.w.draw_if_needed(|r| {
            r.render(buf, w);
        })
    }
    fn shot(&mut self, name: &str) {
        self.pump(30);
        let Ok(dir) = std::env::var("PLANNER_SHOTS") else { return };
        std::fs::create_dir_all(&dir).unwrap();
        let f = std::fs::File::create(format!("{dir}/{name}.png")).unwrap();
        let mut e = png::Encoder::new(std::io::BufWriter::new(f), self.size.0, self.size.1);
        e.set_color(png::ColorType::Rgb);
        let raw: Vec<u8> = self.buf.iter().flat_map(|p| [p.r, p.g, p.b]).collect();
        e.write_header().unwrap().write_image_data(&raw).unwrap();
    }
    fn send(&mut self, e: E) {
        self.w.window().dispatch_event(e);
        self.pump(0);
    }
    fn at(&self, label: &str) -> LogicalPosition {
        let e = ElementHandle::find_by_accessible_label(&self.ui, label).next().unwrap_or_else(|| panic!("«{label}» non è a schermo"));
        let (p, s) = (e.absolute_position(), e.size());
        LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
    }
    fn click_at(&mut self, position: LogicalPosition, button: B) {
        self.send(E::PointerMoved { position });
        self.send(E::PointerPressed { position, button });
        self.send(E::PointerReleased { position, button });
        self.pump(10);
    }
    fn click(&mut self, label: &str) {
        let p = self.at(label);
        self.click_at(p, B::Left);
    }
    /// Clic sulla riga dell'albero.
    fn pick(&mut self, title: &str) {
        let p = self.row(title);
        self.click_at(p, B::Left);
    }
    fn key(&mut self, k: impl Into<SharedString>) {
        let text = k.into();
        self.send(E::KeyPressed { text: text.clone() });
        self.send(E::KeyReleased { text });
        self.pump(5);
    }
    fn ctrl(&mut self, k: impl Into<SharedString>) {
        self.send(E::KeyPressed { text: Key::Control.into() });
        self.key(k);
        self.send(E::KeyReleased { text: Key::Control.into() });
    }
    fn typing(&mut self, t: &str) {
        for c in t.chars() {
            self.key(c);
        }
    }
    /// Centro della riga dell'albero (lo stesso titolo può stare anche in schede e colonna).
    fn row(&self, title: &str) -> LogicalPosition {
        let e = ElementHandle::find_by_accessible_label(&self.ui, title)
            .find(|e| e.accessible_role() == Some(i_slint_backend_testing::AccessibleRole::ListItem)).unwrap();
        let (p, s) = (e.absolute_position(), e.size());
        LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
    }
    fn drag(&mut self, from: &str, to: &str, dy: f32) {
        let (a, mut b) = (self.row(from), self.row(to));
        b.y += dy;
        self.send(E::PointerMoved { position: a });
        self.send(E::PointerPressed { position: a, button: B::Left });
        for i in 1..=8 {
            let f = i as f32 / 8.0;
            self.send(E::PointerMoved { position: LogicalPosition::new(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f) });
            self.pump(5);
        }
        self.shot("trascinamento");
        self.send(E::PointerReleased { position: b, button: B::Left });
        self.pump(20);
    }
    /// Righe a schermo: "numero titolo".
    fn tree(&self) -> Vec<String> {
        self.ui.get_rows().iter().map(|r| format!("{} {}", r.num, r.title)).collect()
    }
    fn msg(&self) -> String {
        self.ui.get_message().into()
    }
}

fn open(name: &str, size: (u32, u32), scale: f32, fill: impl FnOnce(&mut Db)) -> (T, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("planner-ui-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("t.db");
    let mut db = Db::open(&path).unwrap();
    fill(&mut db);
    let w = MinimalSoftwareWindow::new(RepaintBufferType::ReusedBuffer);
    let (tx, jobs) = channel();
    slint::platform::set_platform(Box::new(Fake(w.clone(), tx))).unwrap();
    // Le prove cercano i pulsanti per nome: in italiano, dove non serve altro.
    let mut prefs = Prefs::default();
    prefs.set("lang", "it");
    let ui = planner_app::create(db, prefs).unwrap();
    ui.show().unwrap();
    w.window().dispatch_event(E::ScaleFactorChanged { scale_factor: scale });
    w.set_size(slint::PhysicalSize::new(size.0, size.1));
    w.window().dispatch_event(E::WindowActiveChanged(true));
    let mut t = T { ui, w, jobs, size, scale, buf: vec![Rgb8Pixel::default(); (size.0 * size.1) as usize] };
    t.pump(50);
    (t, path)
}

fn agent(db: &mut Db, ops: &str) -> Outcome {
    db.apply(1, ops, ApplyOpts { actor: "LM Studio", agent: true, base_rev: None, dry_run: false }).unwrap()
}

#[test]
fn everyday_use() {
    let (mut t, path) = open("uso", (1700, 1025), 1.25, |_| {});
    t.shot("01-vuoto");

    // Nuovo progetto dalla finestra di dialogo.
    t.click("Nuovo progetto");
    t.typing("RoboSuite");
    t.shot("02-dialogo");
    t.key(Key::Return);
    assert_eq!(t.ui.get_project_name(), "RoboSuite", "{}", t.msg());
    assert_eq!(t.ui.get_dialog(), "");

    // Attività create e rinominate da tastiera.
    t.click("Nuova attività");
    assert_ne!(t.ui.get_edit_id(), 0);
    t.typing("Sviluppo");
    t.key(Key::Return);
    assert_eq!(t.tree(), ["1 Sviluppo"]);
    t.click("Nuova sottoattività");
    t.typing("Motore");
    t.key(Key::Return);
    t.key(Key::Return); // Invio sull'albero: nuova attività accanto
    t.typing("Rete");
    t.key(Key::Return);
    assert_eq!(t.tree(), ["1 Sviluppo", "1.1 Motore", "1.2 Rete"]);
    t.click("Nuova scheda");
    t.typing("Test");
    t.key(Key::Return);
    assert_eq!(t.tree(), ["1 Sviluppo", "1.1 Motore", "1.2 Rete", "2 Test"]);

    // Spunta, avanzamento, annulla e ripeti.
    t.click("Fatta: Motore");
    assert_eq!((t.ui.get_done(), t.ui.get_total()), (1, 3));
    t.ctrl("z");
    assert_eq!(t.ui.get_done(), 0);
    t.ctrl("y");
    assert_eq!(t.ui.get_done(), 1);

    // Trascinamento: sopra, dentro, e dentro se stesso (vietato).
    t.drag("Rete", "Motore", -13.0);
    assert_eq!(t.tree(), ["1 Sviluppo", "1.1 Rete", "1.2 Motore", "2 Test"], "{}", t.msg());
    assert!(t.row("Test").y > t.row("Motore").y);
    t.ctrl("z");
    assert_eq!(t.tree()[1], "1.1 Motore");

    // Pulsante Salva e Ctrl+S: il testo va nel file senza cambiare riga.
    t.click("Rete");
    let id = t.ui.get_sel() as i64;
    for (note, key) in [("col pulsante", false), ("coi tasti", true)] {
        t.ui.set_d_note(note.into());
        t.ui.invoke_act("draft".into(), 0, "note".into());
        assert_ne!(Db::open(&path).unwrap().note(id).unwrap(), note);
        if key { t.ctrl("s") } else { t.click("Salva (Ctrl+S)") }
        assert_eq!(Db::open(&path).unwrap().note(id).unwrap(), note, "{}", t.msg());
        assert_eq!((t.msg().as_str(), t.ui.get_sel() as i64), ("Tutto salvato", id));
    }
    t.shot("05-salva");

    // Pannello: testo salvato quando si passa a un'altra riga, sul nodo giusto.
    t.click("Rete");
    let rete = t.ui.get_sel();
    t.ui.set_d_note("descrizione lunga".into());
    t.ui.invoke_act("draft".into(), 0, "note".into());
    assert_eq!(t.ui.get_saved(), "");
    t.click("Motore");
    t.click("Rete");
    assert_eq!(t.ui.get_d_note(), "descrizione lunga");
    t.ui.set_d_due("31/02/2027".into());
    t.ui.invoke_act("draft".into(), 0, "due".into());
    t.ui.invoke_act("flush".into(), 0, "".into());
    assert!(t.ui.get_message_error() && t.msg().contains("data non valida"));
    // La data sbagliata resta lì da correggere.
    assert_eq!((t.ui.get_d_due().as_str(), t.ui.get_unsaved()), ("31/02/2027", true));
    t.ui.set_d_due("5/1/2020".into());
    t.ui.invoke_act("draft".into(), 0, "due".into());
    t.ui.invoke_act("flush".into(), 0, "".into());
    assert_eq!((t.ui.get_d_due().as_str(), t.ui.get_overdue()), ("05/01/2020", 1));
    t.shot("03-albero");

    // Ricerca scritta nella casella, con attesa di 150 ms.
    t.ctrl("f");
    t.typing("mot");
    t.pump(200);
    assert_eq!(t.ui.get_rows().row_count(), 1);
    t.shot("04-ricerca");
    t.key(Key::Escape);
    assert_eq!(t.ui.get_rows().row_count(), 4);

    // Un agente scrive da un'altra connessione, con l'interfaccia aperta.
    let mut other = Db::open(&path).unwrap();
    let start = Instant::now();
    agent(&mut other, "add root \"Dall'agente\" as $a prio=critical who=Luca\nadd $a \"Figlio\"");
    while !t.tree().iter().any(|r| r.contains("Dall'agente")) {
        assert!(start.elapsed() < Duration::from_secs(1), "modifica esterna non comparsa entro 1 secondo");
        t.pump(10);
    }
    println!("modifica dell'agente a schermo dopo {} ms", start.elapsed().as_millis());
    // Il testo in scrittura sopravvive a una modifica esterna.
    t.click("Rete");
    t.ui.set_d_note("sto scrivendo".into());
    t.ui.invoke_act("draft".into(), 0, "note".into());
    assert!(matches!(agent(&mut other, &format!("set n{rete} status=doing")), Outcome::Proposal(_)));
    t.pump(600);
    assert_eq!(t.ui.get_d_status(), 0, "senza il sì non cambia nulla");
    assert_eq!(t.ui.get_proposals().row_data(0).unwrap().diff, "", "le modifiche si calcolano solo nella vista Proposte");
    t.click("Proposte");
    assert!(t.ui.get_proposals().row_data(0).unwrap().diff.contains("\"Rete\" status: todo => doing"));
    let id = other.proposals().unwrap()[0].id;
    other.approve(id).unwrap();
    t.click("Attività");
    t.pump(600);
    assert_eq!((t.ui.get_d_note().as_str(), t.ui.get_d_status()), ("sto scrivendo", 1));
    t.ui.invoke_act("flush".into(), 0, "".into());

    // Proposta di eliminazione: niente succede senza approvazione.
    assert!(matches!(agent(&mut other, &format!("del n{rete}")), Outcome::Proposal(_)));
    t.pump(600);
    assert_eq!(t.ui.get_proposals().row_count(), 1);
    assert!(t.tree().iter().any(|r| r.contains("Rete")));
    t.click("Proposte");
    t.shot("05-proposte");
    t.click("Approva");
    assert_eq!(t.ui.get_proposals().row_count(), 0);
    assert!(!t.tree().iter().any(|r| r.contains("Rete")));
    t.click("Cronologia");
    t.shot("06-cronologia");
    t.click("Impostazioni");
    t.shot("07-impostazioni");
    t.click("Torna al progetto");
    t.click("Attività");
    t.ctrl("z");

    // Schede e progetto eliminato e ripristinato.
    t.click("Chiudi scheda Test");
    assert_eq!(t.ui.get_tabs().row_count(), 3);
    t.ui.set_dialog("delete".into());
    t.pump(20);
    t.ui.invoke_act("dialog-ok".into(), 0, "".into());
    assert_eq!(t.ui.get_project_id(), 0);
    t.click("Annulla");
    assert_eq!(t.ui.get_project_name(), "RoboSuite");
    assert!(t.scale > 1.0);
}

/// Pannelli, tendine, calendario, menu e casi limite.
#[test]
fn panels_and_menus() {
    let (mut t, path) = open("pannelli", (1700, 1025), 1.25, |db| {
        db.create_project("Uno", "x").unwrap();
        db.create_project("Due", "x").unwrap();
        db.apply(1, "add root \"Core\" as $c\nadd $c \"Alfa\" who=Anna tags=ui\nadd $c \"Beta\" who=Luca tags=\"ui,core\"\nadd root \"Vuoto\"",
            ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false }).unwrap();
    });
    let db = Db::open(&path).unwrap();
    let combo = |t: &T, i: usize| {
        let e = ElementHandle::find_by_element_type_name(&t.ui, "ComboBox").nth(i).unwrap();
        let (p, s) = (e.absolute_position(), e.size());
        LogicalPosition::new(p.x + s.width / 2.0, p.y + s.height / 2.0)
    };
    // Tendine del pannello: tipo, stato, priorità.
    t.click("Alfa");
    for (i, downs) in [(1, 1), (2, 4)] {
        let p = combo(&t, i);
        t.click_at(p, B::Left);
        for _ in 0..downs {
            t.key(Key::DownArrow);
        }
        t.key(Key::Return);
        t.pump(30);
    }
    t.shot("10-tendine");
    let n = db.node(2).unwrap();
    assert_eq!((n.status, n.prio), (1, 4), "{}", t.msg());

    // Calendario.
    t.click("Scegli la data");
    t.pump(50);
    t.shot("11-calendario");
    let today = db.today().unwrap();
    // Dentro un popup le coordinate sono relative al popup: origine da main.slint.
    let p = t.at("Giorno 15");
    t.click_at(LogicalPosition::new(p.x + 1360.0 - 252.0 - 16.0, p.y + 430.0), B::Left);
    t.pump(50);
    assert_eq!(db.node(2).unwrap().due, Some(format!("{}15", &today[..8])), "{}", t.msg());
    assert_eq!(db.weekday("2026-12-28").unwrap(), 0);

    // Descrizione scritta davvero nella casella, salvata cambiando riga.
    let e = ElementHandle::find_by_element_type_name(&t.ui, "TextEdit").next().unwrap();
    let (p, s) = (e.absolute_position(), e.size());
    t.click_at(LogicalPosition::new(p.x + s.width / 2.0, p.y + 20.0), B::Left);
    t.typing("nota \"vera\"");
    t.key(Key::Return);
    t.typing("riga 2");
    t.click("Beta");
    assert_eq!(db.note(2).unwrap(), "nota \"vera\"\nriga 2");
    assert_eq!(db.note(3).unwrap(), "");

    // Dipendenze: aggiunta, ciclo rifiutato, tolta.
    t.click("Dipendenze");
    t.ui.set_d_dep("alfa".into());
    t.ui.invoke_act("dep-add".into(), 0, "".into());
    t.pump(20);
    t.shot("12-dipendenze");
    assert_eq!(db.deps(3).unwrap(), [2]);
    t.click("Alfa");
    t.ui.set_d_dep("n3".into());
    t.ui.invoke_act("dep-add".into(), 0, "".into());
    assert!(t.ui.get_message_error() && t.msg().contains("circolare"), "{}", t.msg());
    t.click("Beta");
    t.click("Togli dipendenza Alfa");
    assert!(db.deps(3).unwrap().is_empty());
    t.click("Allegati");
    t.shot("13-allegati");
    t.click("Proprietà");

    // Menu con il tasto destro.
    let p = t.at("Beta");
    t.click_at(p, B::Right);
    t.pump(50);
    t.shot("14-menu");
    t.key(Key::Escape);

    // Filtri.
    t.click("Filtri");
    t.ui.set_f_tag(1);
    t.ui.invoke_act("filter".into(), 0, "".into());
    t.pump(20);
    t.shot("15-filtri");
    assert_eq!(t.tree(), ["n3 Beta"]);
    t.click("Azzera");
    assert_eq!(t.ui.get_rows().row_count(), 4);

    // Grafici: numeri giusti, clic su piano e scadenza, aggiornati da un altro processo.
    let count = |m: slint::ModelRc<planner_app::Slice>| m.iter().map(|s| s.count).collect::<Vec<_>>();
    assert_eq!((count(t.ui.get_states()), count(t.ui.get_prios())), (vec![0, 1, 0, 2], vec![1, 0, 0, 0, 2]));
    t.click("Dashboard");
    t.shot("17-dashboard");
    assert_eq!(t.ui.get_states().iter().last().unwrap().to, 1.0);
    t.click("Vai a Alfa");
    assert_eq!((t.ui.get_view().as_str(), t.ui.get_sel()), ("tree", 2));
    t.shot("18-overview");
    let mut other = Db::open(&path).unwrap();
    other.apply(1, "add n1 \"Gamma\" status=done prio=low", ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false }).unwrap();
    t.pump(600);
    assert_eq!((count(t.ui.get_states()), count(t.ui.get_prios())), (vec![1, 1, 0, 2], vec![1, 0, 0, 1, 2]));
    t.shot("19-fetta");
    t.ctrl("z");
    t.click("Apri il piano Core");
    assert_eq!(t.ui.get_tab_id(), 1);
    t.click("Overview");

    // Trascinare un genitore dentro il figlio: rifiutato, niente cambia.
    let before = t.tree();
    t.drag("Alfa", "Vuoto", 0.0);
    assert_eq!(db.node(2).unwrap().parent_id, Some(4), "{}", t.msg());
    t.ctrl("z");
    assert_eq!(t.tree(), before);
    t.drag("Core", "Alfa", 0.0);
    assert!(t.msg().contains("se stesso"), "{}", t.msg());
    assert_eq!(t.tree(), before);

    // Tastiera: frecce, comprimi, spazio, Canc.
    t.click("Alfa");
    t.key(Key::DownArrow);
    assert_eq!(t.ui.get_sel(), 3);
    t.key(" ");
    assert_eq!(db.node(3).unwrap().status, 3);
    t.key(Key::LeftArrow);
    assert_eq!(t.ui.get_sel(), 1);
    t.key(Key::LeftArrow);
    assert_eq!(t.tree(), ["1 Core", "2 Vuoto"]);
    t.key(Key::RightArrow);
    t.key(" "); // tutto il gruppo
    assert_eq!(db.node(1).unwrap().done, 2);
    t.key(Key::Delete);
    assert_eq!(t.tree(), ["1 Vuoto"]);
    t.ctrl("z");
    assert_eq!(t.ui.get_rows().row_count(), 4);

    // Esc durante la rinomina non cambia il titolo.
    t.click("Alfa");
    t.key(Key::F2);
    t.typing("xxx");
    t.key(Key::Escape);
    assert_eq!(db.node(2).unwrap().title, "Alfa");
    // Cambiare progetto mentre si scrive salva sul progetto giusto.
    t.key(Key::F2);
    t.typing("Alfa 2");
    t.click("Due");
    assert_eq!(db.node(2).unwrap().title, "Alfa 2");
    assert_eq!((t.ui.get_project_name().as_str(), t.ui.get_sel()), ("Due", 0));
    t.shot("16-progetto-vuoto");
}

/// 10.000 nodi tutti aperti, finestra grande come lo schermo 3440x1440.
#[test]
#[ignore = "misura: lanciare con --release"]
fn big_tree_speed() {
    let (mut t, _) = open("grande", (3440, 1440), 1.25, |db| {
        db.create_project("Grande", "x").unwrap();
        let mut ops = String::new();
        for a in 0..10 {
            ops += &format!("add root \"Area {a}\" as $a{a}\n");
            for b in 0..27 {
                ops += &format!("add $a{a} \"Gruppo {a}.{b}\" as $b{a}_{b}\n");
                for c in 0..36 {
                    ops += &format!("add $b{a}_{b} \"Attività numero {c}\" prio={} who=Luca due=2027-03-0{} status={}\n", c % 5, c % 9 + 1, c % 4);
                }
            }
        }
        let t = Instant::now();
        db.apply(1, &ops, ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false }).unwrap();
        println!("creazione di 10.000 nodi: {} ms", t.elapsed().as_millis());
    });
    let i = Instant::now();
    t.ui.invoke_act("expand-all".into(), 0, "".into());
    println!("espandi tutto ({} righe): {} ms", t.ui.get_rows().row_count(), i.elapsed().as_millis());
    assert_eq!(t.ui.get_rows().row_count(), 10_000);
    t.pump(50);
    let p = t.at("Attività numero 3");
    let mut ms: Vec<f64> = vec![];
    for i in 0..300 {
        t.w.window().dispatch_event(E::PointerScrolled { position: p, delta_x: 0.0, delta_y: if i % 50 == 49 { -3000.0 } else { -60.0 } });
        slint::platform::update_timers_and_animations();
        let s = Instant::now();
        if t.draw() {
            ms.push(s.elapsed().as_secs_f64() * 1000.0);
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    if cfg!(windows) {
        let c = format!("$p=Get-Process -Id {}; '{{0:n0}} MB in uso, {{1:n0}} MB privati' -f ($p.WorkingSet64/1MB),($p.PrivateMemorySize64/1MB)", std::process::id());
        let o = std::process::Command::new("powershell").args(["-NoProfile", "-c", &c]).output().unwrap();
        println!("RAM con 10.000 righe aperte: {}", String::from_utf8_lossy(&o.stdout).trim());
    }
    ms.sort_by(f64::total_cmp);
    println!("scorrimento: {} fotogrammi, mediana {:.1} ms, 95% {:.1} ms, massimo {:.1} ms", ms.len(), ms[ms.len() / 2], ms[ms.len() * 95 / 100], ms[ms.len() - 1]);
    t.shot("08-diecimila");
    t.send(E::PointerScrolled { position: p, delta_x: 0.0, delta_y: 1e6 });
    t.pump(50);
    let i = Instant::now();
    t.click("Fatta: Attività numero 3");
    let check = i.elapsed().as_millis();
    println!("spunta con 10.000 righe aperte, disegno compreso: {} ms", check);
    assert!(check < 1000, "spunta troppo lenta");
    assert!(ms.len() > 200);
    assert!(ms[ms.len() * 95 / 100] < 16.6, "sotto i 60 fps");
}

/// I casi del beta test in cui spariva il testo che si stava scrivendo.
#[test]
fn text_is_never_lost() {
    let (mut t, path) = open("bozze", (1700, 1025), 1.25, |db| {
        db.create_project("P", "x").unwrap();
        db.apply(1, "add root \"Alfa\"\nadd root \"Beta\"\nadd root \"Gamma\"", ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false }).unwrap();
    });
    let mut db = Db::open(&path).unwrap();
    let me = ApplyOpts { actor: "altra finestra", agent: false, base_rev: None, dry_run: false };
    let draft = |t: &mut T, f: &str, v: &str| {
        match f {
            "note" => t.ui.set_d_note(v.into()),
            "who" => t.ui.set_d_who(v.into()),
            _ => t.ui.set_d_title(v.into()),
        }
        t.ui.invoke_act("draft".into(), 0, f.into());
    };

    // Database occupato: il testo resta, la finestra non si chiude, e appena possibile si salva da solo.
    let lock = rusqlite::Connection::open(&path).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    t.pick("Alfa");
    draft(&mut t, "note", "nota preziosa");
    let start = Instant::now();
    t.pick("Beta");
    println!("database occupato: finestra ferma per {} ms", start.elapsed().as_millis());
    assert!(t.ui.get_unsaved() && t.msg().contains("occupato"), "{}", t.msg());
    t.shot("20-non-salvato");
    t.send(E::CloseRequested);
    assert!(t.ui.window().is_visible() && t.ui.get_dialog() == "close");
    t.shot("21-chiusura");
    t.key(Key::Escape);
    assert_eq!(t.ui.get_dialog(), "close", "Esc non scarta il testo");
    t.click("Torna al planner");
    lock.execute_batch("ROLLBACK").unwrap();
    t.pump(2200);
    assert_eq!((db.note(1).unwrap().as_str(), t.ui.get_unsaved()), ("nota preziosa", false));

    // Stesso testo cambiato altrove: si sceglie.
    for (button, theirs, want) in [("Tieni l'altro", "la loro", "la loro"), ("Tieni il mio", "un'altra ancora", "la mia")] {
        t.pick("Gamma");
        t.pick("Alfa");
        draft(&mut t, "note", "la mia");
        db.apply(1, &format!("set n1 note={}", quote(theirs)), ApplyOpts { ..me }).unwrap();
        t.pump(500);
        t.pick("Beta");
        assert_eq!((t.ui.get_dialog().as_str(), db.note(1).unwrap().as_str()), ("conflict", theirs));
        t.shot("22-conflitto");
        t.click(button);
        assert_eq!((t.ui.get_dialog().as_str(), db.note(1).unwrap().as_str(), t.ui.get_unsaved()), ("", want, false));
    }

    // Testo non valido: resta da accorciare, gli altri campi si salvano, e si può scartare.
    t.pick("Beta");
    draft(&mut t, "note", &"x".repeat(50_001));
    draft(&mut t, "who", "Anna\u{202E}");
    t.pick("Gamma");
    t.pick("Beta");
    assert_eq!((t.ui.get_d_note().len(), db.node(2).unwrap().who.as_str(), db.note(2).unwrap().as_str()), (50_001, "Anna", ""));
    t.click("Scarta il testo non salvato");
    assert_eq!((t.ui.get_d_note().as_str(), t.ui.get_unsaved()), ("", false));

    // Rinomina mentre un agente aggiunge centinaia di righe sopra.
    t.pick("Gamma");
    t.key(Key::F2);
    t.typing("Titolo ");
    let mut ops = String::from("add root \"In cima\" as $c\nmv $c parent=root pos=1\n");
    for i in 0..400 {
        ops += &format!("add $c \"riga {i}\"\n");
    }
    db.apply(1, &ops, ApplyOpts { ..me }).unwrap();
    t.pump(500);
    t.ui.invoke_act("expand-all".into(), 0, "".into());
    t.pump(50);
    assert_eq!(db.node(3).unwrap().title, "Titolo");
    t.ui.invoke_act("reveal".into(), 3, "".into());
    t.ui.invoke_act("rename".into(), 3, "".into());
    t.pump(30);
    t.typing("Titolo ");
    db.apply(1, &ops.replace("In cima", "Ancora").replace("riga", "altra"), ApplyOpts { ..me }).unwrap();
    db.apply(1, "mv n1 parent=root pos=9\nmv n2 parent=root pos=9", ApplyOpts { ..me }).unwrap();
    t.pump(500);
    assert!(t.ui.get_edit_row() >= 0, "si sta ancora rinominando");
    t.typing("intero");
    t.shot("23-rinomina");
    t.key(Key::Return);
    assert_eq!(db.node(3).unwrap().title, "Titolo intero", "{}", t.msg());

    // Voce eliminata mentre ci si scrive: il testo si può copiare.
    t.ui.invoke_act("collapse-all".into(), 0, "".into());
    t.ui.invoke_act("reveal".into(), 3, "".into());
    t.pump(50);
    draft(&mut t, "note", "testo da salvare");
    db.apply(1, "del n3", ApplyOpts { ..me }).unwrap();
    t.pump(500);
    assert_eq!((t.ui.get_dialog().as_str(), t.ui.get_dlg_mine().as_str()), ("lost", "testo da salvare"));
    t.shot("24-eliminata");
    t.click("Chiudi");
    assert_eq!((t.ui.get_dialog().as_str(), t.ui.get_unsaved()), ("", false));

    // Esc durante il trascinamento: non si sposta nulla. Il successivo funziona.
    let order = |t: &T| t.tree().join("|");
    let before = order(&t);
    let (a, b) = (t.row("Alfa"), t.row("Beta"));
    t.send(E::PointerMoved { position: a });
    t.send(E::PointerPressed { position: a, button: B::Left });
    for i in 1..=8 {
        t.send(E::PointerMoved { position: LogicalPosition::new(a.x, a.y + (b.y - a.y) * i as f32 / 8.0) });
    }
    t.key(Key::Escape);
    t.send(E::PointerMoved { position: b });
    t.send(E::PointerReleased { position: b, button: B::Left });
    t.pump(20);
    assert_eq!(order(&t), before, "Esc deve annullare");
    t.drag("Alfa", "Beta", 0.0);
    assert_eq!(db.node(1).unwrap().parent_id, Some(2));

    // Il numero di una proposta tolta torna libero: non si approva mai un testo diverso da quello letto.
    let ask = |db: &mut Db, title: &str| match agent(db, &format!("set n2 title={}", quote(title))) {
        Outcome::Proposal(id) => id,
        o => panic!("{o:?}"),
    };
    let first = ask(&mut db, "innocua");
    t.pump(500);
    t.click("Proposte");
    db.reject(first).unwrap();
    assert_eq!(ask(&mut db, "scambiata"), first);
    t.ui.invoke_act("approve".into(), first as i32, "".into());
    assert!(t.msg().contains("rileggila") && db.node(2).unwrap().title == "Beta", "{}", t.msg());
    assert!(t.ui.get_proposals().row_data(0).unwrap().diff.contains("scambiata"));
    t.click("Rifiuta");
    assert_eq!(t.ui.get_proposals().row_count(), 0);

    // Progetto nuovo proposto da un'AI: si vede solo dopo il sì.
    db.propose_project("Dall'AI", "add root \"Prima\"", "LM Studio").unwrap();
    t.pump(500);
    t.click("Proposte");
    t.shot("25-progetto-proposto");
    t.click("Approva");
    assert_eq!((t.ui.get_project_name().as_str(), t.tree()), ("Dall'AI", vec!["1 Prima".to_string()]));
    // Senza testo in sospeso basta il sì. Qui non c'è l'icona accanto all'orologio, quindi la X esce.
    t.send(E::CloseRequested);
    assert_eq!((t.ui.get_dialog().as_str(), t.ui.window().is_visible()), ("confirm", true));
    t.key(Key::Return);
    assert!(!t.ui.window().is_visible());
}

/// Un file rovinato si dice chiaramente: non sembra un workspace vuoto.
#[test]
fn damaged_file_is_not_empty() {
    let dir = std::env::temp_dir().join(format!("planner-ui-{}-rotto-origine", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let src = dir.join("a.db");
    let mut db = Db::open(&src).unwrap();
    db.create_project("P", "x").unwrap();
    drop(db);
    // Si rovina la tabella dei progetti lasciando buona l'intestazione.
    let raw = rusqlite::Connection::open(&src).unwrap();
    let page = raw.query_row("SELECT rootpage FROM sqlite_schema WHERE name='project'", [], |r| r.get::<_, i64>(0)).unwrap() as usize;
    raw.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())).unwrap();
    drop(raw);
    let mut bytes = std::fs::read(&src).unwrap();
    bytes[(page - 1) * 4096..page * 4096].fill(0xAA);
    std::fs::write(&src, bytes).unwrap();
    let db = match Db::open(&src) {
        Ok(db) => db,
        Err(e) => return println!("rifiutato all'apertura: {e}"),
    };
    let (mut t, _) = open("rotto", (1700, 1025), 1.25, |d| *d = db);
    assert_ne!(t.ui.get_fatal(), "", "{}", t.msg());
    t.shot("26-rovinato");
}

/// Impostazioni: ogni voce ha un effetto vero.
#[test]
fn settings_work() {
    let (mut t, path) = open("impostazioni", (1700, 1025), 1.25, |db| {
        let p = db.create_project("Casa", "x").unwrap();
        db.create_project("Segreto", "x").unwrap();
        db.apply(p, "add root \"Cucina\" as $c\nadd $c \"Forno\" status=done\nadd $c \"Tavolo\" due=2020-03-09 prio=high\nadd root \"Bagno\" status=done",
            ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false }).unwrap();
    });
    let other = Db::open(&path).unwrap();
    let set = |t: &mut T, k: &str, v: &str| {
        t.ui.invoke_set_opt(k.into(), v.into());
        t.pump(20);
    };
    let opt = |t: &T, k: &str| t.ui.get_opts().iter().find(|o| o.key == k).unwrap_or_else(|| panic!("manca {k}"));
    t.shot("30-elenco-prima");
    t.ctrl(",");
    assert_eq!(t.ui.get_view(), "settings");

    // Ogni categoria si apre, ha voci e si vede.
    let cats: Vec<String> = t.ui.get_cats().iter().map(|c| c.title.into()).collect();
    assert_eq!(cats.len(), 12);
    for (i, c) in cats.iter().enumerate() {
        t.click(c);
        assert_eq!(t.ui.get_cat(), i as i32);
        assert!(t.ui.get_opts().row_count() > 3, "{c}");
        t.shot(&format!("31-{i:02}"));
    }

    // Aspetto: clic veri su un colore, poi temi.
    t.click("Aspetto e temi");
    // Barra degli aggiornamenti: ogni stato ha i suoi pulsanti. In memoria non parte nessun collegamento.
    t.ui.set_update_version("9.9.9".into());
    t.ui.set_update_auto(true);
    for (n, button) in [(1, "Sì, avvisami"), (2, "Scarica"), (4, "Aggiorna adesso")] {
        t.ui.set_update_bar(n);
        t.shot(&format!("70-aggiornamento-{n}"));
        t.at(button);
    }
    t.click("Più tardi");
    assert_eq!(t.ui.get_update_bar(), 0);
    t.ui.set_update_bar(1);
    t.pump(20);
    t.click("No, grazie");
    assert_eq!(t.ui.get_update_bar(), 0);

    let blue = t.ui.global::<Theme>().get_blue();
    t.click("Colore 7");
    assert_ne!(t.ui.global::<Theme>().get_blue(), blue);
    set(&mut t, "theme", "2");
    let dark = t.ui.global::<Theme>().get_bg();
    assert!(dark.to_argb_u8().red < 60);
    t.shot("32-scuro-temi");
    set(&mut t, "color:bg", "#102030");
    assert_eq!(opt(&t, "theme_name").value, "Il mio tema", "dal tema di serie nasce una copia");
    assert_eq!(t.ui.global::<Theme>().get_bg().to_argb_u8().blue, 0x30);
    set(&mut t, "color:bg", "rosso");
    assert!(t.msg().contains("colore non valido"), "{}", t.msg());
    set(&mut t, "color:text", "#203040");
    assert!(t.ui.get_opts().iter().any(|o| o.title.contains("si legge male")));
    set(&mut t, "color:accent", "open");
    // Ruota: in alto al bordo verde-giallo pieno (90°), al centro bianco, poi la barra della luminosità.
    set(&mut t, "color:text", "#e5e7eb");
    for _ in 0..40 {
        let y = ElementHandle::find_by_accessible_label(&t.ui, "Ruota dei colori").next().map(|e| e.absolute_position().y);
        if y.is_some_and(|y| y < 450.0) { break; }
        t.send(E::PointerScrolled { position: LogicalPosition::new(800.0, 500.0), delta_x: 0.0, delta_y: -60.0 });
        t.pump(20);
    }
    t.shot("33-ruota");
    let e = ElementHandle::find_by_accessible_label(&t.ui, "Ruota dei colori").next().unwrap();
    let (p, z) = (e.absolute_position(), e.size());
    let color = |t: &T| u32::from_str_radix(&opt(t, "color:accent").value[1..], 16).unwrap();
    let near = |a: u32, b: u32| [16, 8, 0].iter().all(|s| ((a >> s & 255) as i32 - (b >> s & 255) as i32).abs() < 8);
    let full = |t: &mut T| { let b = t.at("Luminosità"); t.click_at(LogicalPosition::new(b.x, b.y - z.height / 2.0 + 1.0), B::Left) };
    full(&mut t);
    t.click_at(LogicalPosition::new(p.x + z.width / 2.0, p.y + 1.0), B::Left);
    assert!(near(color(&t), 0x80ff00), "{:06x}", color(&t));
    t.click_at(LogicalPosition::new(p.x + z.width / 2.0, p.y + z.height / 2.0), B::Left);
    assert!(near(color(&t), 0xffffff), "{:06x}", color(&t));
    // Trascinando fuori dalla ruota si resta sul bordo: rosso.
    t.send(E::PointerPressed { position: LogicalPosition::new(p.x + z.width / 2.0, p.y + z.height / 2.0), button: B::Left });
    for i in 1..=20 {
        t.send(E::PointerMoved { position: LogicalPosition::new(p.x + z.width / 2.0 + z.width * i as f32 / 30.0, p.y + z.height / 2.0) });
    }
    t.send(E::PointerReleased { position: LogicalPosition::new(p.x + z.width * 1.16, p.y + z.height / 2.0), button: B::Left });
    assert!(near(color(&t), 0xff0000), "{:06x}", color(&t));
    t.click("Luminosità");
    assert!(near(color(&t), 0x800000), "{:06x}", color(&t));
    // Il codice scritto a mano sposta la ruota.
    set(&mut t, "color:accent", "#5aa2ff");
    t.pump(20);
    t.shot("33-colore-aperto");
    set(&mut t, "theme_name", "Notte");
    assert_eq!(opt(&t, "theme_name").value, "Notte");
    set(&mut t, "theme_do", "3");
    assert_eq!(t.ui.get_dialog(), "confirm", "eliminare un tema chiede conferma");
    t.shot("34-conferma");
    t.click("Conferma");
    assert!(!t.ui.get_opts().iter().any(|o| o.key == "theme_name"));

    // Testo, zoom.
    let rows = t.ui.global::<Theme>().get_row();
    t.click("Testo e dimensioni");
    assert!(opt(&t, "font").list.row_count() > 20);
    for _ in 0..4 {
        t.click("Aumenta: Dimensione del testo");
    }
    set(&mut t, "density", "2");
    assert!(t.ui.global::<Theme>().get_row() > rows);
    let scale = t.ui.window().scale_factor();
    t.ctrl("+");
    assert!((t.ui.window().scale_factor() / scale - 1.1).abs() < 0.01);
    t.shot("35-testo-grande");
    t.ctrl("0");
    assert!((t.ui.window().scale_factor() / scale - 1.0).abs() < 0.01);

    // Elenco: colonne, ordine, finite nascoste.
    t.click("Elenco attività");
    set(&mut t, "col:prio", "off");
    set(&mut t, "col:who", "up");
    set(&mut t, "done", "3");
    set(&mut t, "zebra", "on");
    set(&mut t, "guides", "on");
    assert_eq!((t.ui.get_w_prio(), t.ui.get_o_who()), (0.0, 2));
    t.click("Torna al progetto");
    assert_eq!(t.ui.get_view(), "tree");
    assert_eq!(t.tree(), ["1 Cucina", "1.2 Tavolo"], "i numeri restano quelli veri");
    t.shot("36-elenco-scuro");
    t.ui.invoke_act("settings".into(), 3, "".into());
    set(&mut t, "done", "0");

    // Date.
    set(&mut t, "date", "1");
    assert!(t.ui.get_rows().iter().any(|r| r.due == "2020-03-09" && r.overdue));
    set(&mut t, "date", "0");
    assert!(t.ui.get_rows().iter().any(|r| r.due == "09/03/2020"));

    // Valori delle attività nuove, modelli.
    set(&mut t, "new_prio", "3");
    set(&mut t, "new_kind", "2");
    set(&mut t, "new_top", "1");
    set(&mut t, "new_who", "Ada");
    t.ui.invoke_act("settings".into(), 4, "".into());
    t.pump(10);
    set(&mut t, "template_new", "0");
    assert_eq!(t.ui.get_templates().row_count(), 2);
    t.click("Torna al progetto");
    t.ui.invoke_act("select".into(), 0, "".into());
    t.ctrl("n");
    t.key(Key::Return);
    let r = t.ui.get_rows().row_data(0).unwrap();
    assert_eq!((r.title.as_str(), r.prio, r.kind, r.who.as_str()), ("Nuova attività", 3, 2, "Ada"));
    t.send(E::KeyPressed { text: Key::Control.into() });
    t.send(E::KeyPressed { text: Key::Shift.into() });
    t.key("N");
    t.send(E::KeyReleased { text: Key::Shift.into() });
    t.send(E::KeyReleased { text: Key::Control.into() });
    assert_eq!(t.ui.get_dialog(), "new");
    t.ui.set_dlg_name("Copia".into());
    t.ui.set_dlg_template(1);
    t.shot("37-nuovo-da-modello");
    t.click("Crea");
    assert_eq!(t.ui.get_project_name(), "Copia");
    assert_eq!(t.tree()[0], "1 Cucina");
    assert!(t.ui.get_rows().iter().all(|r| r.status == 0), "un modello non copia gli stati");

    // Conferma prima di eliminare.
    set(&mut t, "confirm_delete", "on");
    let n = t.tree().len();
    t.pick("Bagno");
    t.key(Key::Delete);
    assert_eq!((t.ui.get_dialog().as_str(), t.tree().len()), ("confirm", n));
    t.click("Conferma");
    assert_eq!(t.tree().len(), n - 1);

    // Scorciatoie: clic, tasti premuti, conflitto rifiutato.
    t.ui.invoke_act("settings".into(), 8, "".into());
    t.pump(20);
    t.click("Cambia tasti: Cerca");
    t.ctrl("n");
    assert!(t.msg().contains("Nuova attività"), "{}", t.msg());
    assert_eq!(t.ui.get_dialog(), "");
    t.ctrl("k");
    assert_eq!(opt(&t, "key:find").value, "Ctrl+K");
    t.shot("38-scorciatoie");
    t.click("Tasti iniziali: Cerca");
    assert_eq!(opt(&t, "key:find").value, "Ctrl+F");

    // Regole per le AI: scritte nel database.
    t.ui.invoke_act("settings".into(), 7, "".into());
    t.pump(20);
    set(&mut t, "ai_adds", "-");
    set(&mut t, "see:2", "off");
    set(&mut t, "ai_access", "1");
    let r = other.ai_rules().unwrap();
    assert_eq!((r.access, r.adds, r.sees(2), r.sees(1)), (Access::Read, 45, false, true));
    assert_eq!(opt(&t, "ai_adds").enabled, false);

    // Spia: spento, attivo, in uso, errore.
    set(&mut t, "ai_access", "0");
    assert_eq!(t.ui.get_mcp_state(), 0);
    let mut m = McpReport::new(&path).unwrap();
    m.status.client = "LM Studio".into();
    m.send();
    t.pump(700);
    assert_eq!(t.ui.get_mcp_state(), 1);
    (m.status.busy, m.status.at, m.status.calls) = (true, now_ms(), 1);
    m.send();
    t.pump(700);
    assert_eq!(t.ui.get_mcp_state(), 3);
    t.shot("39-spia-in-uso");
    (m.status.busy, m.status.at, m.status.error) = (false, now_ms(), "conflict".into());
    m.send();
    t.pump(700);
    assert_eq!(t.ui.get_mcp_state(), 3, "resta blu un momento");
    t.pump(2600);
    assert_eq!(t.ui.get_mcp_state(), 2);
    assert!(opt(&t, "").kind == "head");
    set(&mut t, "ai_access", "2");
    assert_eq!(t.ui.get_mcp_state(), 0, "accesso spento: rosso anche se è collegata");
    drop(m);

    // Ricerca, inglese.
    t.ui.set_opt_query("backup".into());
    t.ui.invoke_act("opt-search".into(), 0, "".into());
    t.pump(20);
    assert!(t.ui.get_opts().iter().any(|o| o.key == "auto_backup"));
    t.shot("40-ricerca");
    t.ui.set_opt_query("".into());
    set(&mut t, "lang", "1");
    t.ui.invoke_act("settings".into(), 0, "".into());
    t.pump(20);
    assert_eq!(other.setting("lang").unwrap().unwrap(), "en");
    t.shot("41-inglese");
    set(&mut t, "lang", "0");

    // Ripristino: i temi e i progetti restano.
    set(&mut t, "reset_all", "0");
    t.click("Conferma");
    assert_eq!(t.ui.get_w_prio(), 94.0);
    assert_eq!(t.ui.get_scheme(), 1);
    assert_eq!(other.projects().unwrap().len(), 3);

    // Uscita: prima si salva, poi si chiede.
    // Il ripristino riporta anche la lingua iniziale, per la finestra e per le AI.
    assert_eq!(other.setting("lang").unwrap().unwrap(), "en");
    t.click("Back to project");
    t.pick("Cucina");
    t.ui.set_d_note("da salvare".into());
    t.ui.invoke_act("draft".into(), 0, "note".into());
    t.ui.invoke_act("quit".into(), 0, "".into());
    t.pump(20);
    assert_eq!(t.ui.get_dialog(), "confirm");
    t.shot("42-uscita");
    let id = other.search(1, &Filter { q: "Cucina".into(), ..Default::default() }, 1, 0).unwrap();
    let copy = other.search(3, &Filter { q: "Cucina".into(), ..Default::default() }, 1, 0).unwrap();
    assert!([id, copy].iter().flatten().any(|n| other.note(n.id).unwrap() == "da salvare"), "la nota è già nel file");
}

/// Finestra piccola, testo al massimo e inglese: tutto resta raggiungibile. Si guarda nelle immagini.
#[test]
fn small_window_big_text() {
    let (mut t, _) = open("stretta", (900, 700), 1.0, |db| {
        db.create_project("Casa", "x").unwrap();
    });
    for (n, lang) in [("it", "0"), ("en", "1")] {
        t.ui.invoke_set_opt("lang".into(), lang.into());
        for big in [false, true] {
            for _ in 0..8 {
                t.ui.invoke_set_opt("size".into(), if big { "+" } else { "-" }.into());
            }
            for c in [0, 1, 3, 7, 9] {
                t.ui.invoke_act("settings".into(), c, "".into());
                t.shot(&format!("50-{n}-{}-{c}", if big { "grande" } else { "piccolo" }));
                assert!(t.ui.get_opts().row_count() > 3);
            }
        }
        t.ui.invoke_act("view".into(), 0, "back".into());
        t.shot(&format!("51-{n}-elenco"));
    }
}

/// Riquadri a barra, colonne trascinate, allegati aperti e modificati.
#[test]
fn bars_columns_and_attachments() {
    let dir = std::env::temp_dir().join(format!("planner-ui-{}-file", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = |n: &str| dir.join(n).to_string_lossy().into_owned();
    let md = "# Titolo\n\nTesto **grasso** e `codice` con [sito](https://example.com).\n\n- uno\n  - due\n- [x] fatto\n\n1. primo\n2. secondo\n\n> citazione *lunga*\n\n| Nome | Valore |\n|---|---|\n| a | 1 < 2 |\n| b | x_y_z |\n\n```rust\nfn main() {\n    // commento\n    let x = \"ciao\";\n\n    println!(\"{x} {}\", 42);\n}\n```\n\n---\n\n## Altro\n\n![logo](img.png)\n\n- con codice:\n\n  ```json\n  {\"a\": 1}\n  ```\n\n  seguito\n\nfine\n".replace('\n', "\r\n");
    std::fs::write(file("note.md"), &md).unwrap();
    std::fs::write(file("prova.py"), "def f(x):\n    return x + 1\n").unwrap();
    std::fs::write(file("gioco.exe"), b"MZ\0\0").unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(file("img.png")).unwrap(), 60, 30);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&[90, 160, 220].repeat(1800)).unwrap();
    let files = ["note.md", "prova.py", "gioco.exe", "manca.txt"].map(file).join("\n");
    let (mut t, path) = open("barre", (1700, 1025), 1.0, |db| {
        let p = db.create_project("Casa", "x").unwrap();
        db.apply(p, &format!("add root \"Impianto\"\nadd root \"Tetto\"\nset n1 files={}\nset n1 due=2027-01-05 prio=high\nset n2 files={}", quote(&files), quote(&file("prova.py"))), ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false }).unwrap();
    });

    // Colonna sinistra: solo progetti.
    assert_eq!(t.ui.get_side().iter().map(|s| s.title.to_string()).collect::<Vec<_>>(), ["Casa"]);

    // Riquadri: barra e ritorno, uno alla volta e tutti.
    t.shot("60-riquadri");
    t.click("Compatta il riquadro Scadenze");
    t.click("Compatta il riquadro Avanzamento progetto");
    assert_eq!((t.ui.get_chart_cards(), t.ui.get_chart_bars()), (2, 2));
    t.shot("61-due-barre");
    t.click("Compatta il riquadro Riepilogo piani");
    t.click("Compatta il riquadro Attività per priorità");
    t.shot("62-quattro-barre");
    t.click("Espandi il riquadro Riepilogo piani");
    t.click("Espandi il riquadro Attività per priorità");
    t.click("Dashboard");
    t.shot("63-dashboard-barre");
    t.click("Espandi il riquadro Scadenze");
    t.click("Espandi il riquadro Avanzamento progetto");
    assert_eq!((t.ui.get_chart_cards(), t.ui.get_chart_bars()), (4, 0));
    t.ui.invoke_act("view".into(), 0, "tree".into());
    t.pump(20);

    // Colonne: il bordo segue il mouse, il titolo si sposta tra le altre.
    let pull = |t: &mut T, a: LogicalPosition, dx: f32, shot: &str| {
        t.send(E::PointerMoved { position: a });
        t.send(E::PointerPressed { position: a, button: B::Left });
        for i in 1..=10 {
            t.send(E::PointerMoved { position: LogicalPosition::new(a.x + dx * i as f32 / 10.0, a.y) });
        }
        t.shot(shot);
        t.send(E::PointerReleased { position: LogicalPosition::new(a.x + dx, a.y), button: B::Left });
        t.pump(20);
    };
    let left = |t: &T, l: &str| ElementHandle::find_by_accessible_label(&t.ui, l).next().unwrap().absolute_position();
    let mut edge = left(&t, "Colonna Priorità");
    (edge.x, edge.y) = (edge.x - 6.0, edge.y + 15.0);
    let w = t.ui.get_w_prio();
    pull(&mut t, edge, -50.0, "64-larghezza");
    assert_eq!(t.ui.get_w_prio(), w + 50.0);
    assert!((left(&t, "Colonna Priorità").x - 6.0 - (edge.x - 50.0)).abs() < 1.0, "il bordo sta sotto il mouse");
    pull(&mut t, LogicalPosition::new(edge.x - 50.0, edge.y), 900.0, "64-larghezza");
    assert_eq!(t.ui.get_w_prio(), 80.0, "non sparisce");
    let p = t.at("Colonna Scadenza");
    let to = left(&t, "Colonna Stato").x - p.x;
    pull(&mut t, p, to, "65-ordine");
    assert_eq!((t.ui.get_o_due(), t.ui.get_o_state(), t.ui.get_o_prio(), t.ui.get_o_who()), (0, 1, 2, 3), "{}", t.msg());
    let p = t.at("Colonna Scadenza");
    pull(&mut t, p, 1200.0, "65-ordine");
    assert_eq!((t.ui.get_o_state(), t.ui.get_o_due()), (0, 3));

    // Allegati.
    let double = |t: &mut T, l: &str| {
        let mut p = left(t, l);
        (p.x, p.y) = (p.x + 16.0, p.y + 20.0);
        t.click_at(p, B::Left);
        t.click_at(p, B::Left);
        t.pump(600);
    };
    // Dall'icona nella riga: doppio clic apre l'unico file, un clic mostra l'elenco.
    let mut p = left(&t, "Allegati di Tetto");
    (p.x, p.y) = (p.x + 9.0, p.y + 15.0);
    t.click_at(p, B::Left);
    t.click_at(p, B::Left);
    t.pump(600);
    assert!(t.ui.get_doc_open() && t.ui.get_doc_name().contains("prova.py"), "{}", t.msg());
    t.key(Key::Escape);
    assert!(!t.ui.get_doc_open());
    t.click("Allegati di Impianto");
    assert_eq!((t.ui.get_sel(), t.ui.get_panel_tab(), t.ui.get_files().row_count(), t.ui.get_doc_open()), (1, 2, 4, false));
    t.shot("66-allegati");
    double(&mut t, "Apri note.md");
    assert!(t.ui.get_doc_open(), "{}", t.msg());
    t.shot("67-anteprima");
    t.click("Scheda Modifica");
    t.ctrl(Key::Home);
    t.typing("Ciao ");
    assert!(t.ui.get_doc_dirty());
    t.shot("68-modifica");
    t.click("Scheda Anteprima");
    assert!(t.ui.get_doc_rows().row_count() > 5);
    t.ctrl("s");
    assert!(!t.ui.get_doc_dirty(), "{}", t.msg());
    assert_eq!(std::fs::read_to_string(file("note.md")).unwrap(), format!("Ciao {md}"), "cambia solo ciò che si è scritto");

    // Cambiato da un altro programma: si chiede.
    t.click("Scheda Modifica");
    t.typing("X");
    std::fs::write(file("note.md"), "altro").unwrap();
    t.ctrl("s");
    assert_eq!(t.ui.get_dialog(), "confirm");
    t.shot("69-sovrascrivere");
    t.key(Key::Escape);
    assert_eq!(std::fs::read_to_string(file("note.md")).unwrap(), "altro");
    // Chiudere con modifiche: si chiede, e annullando il testo resta.
    t.key(Key::Escape);
    assert_eq!(t.ui.get_dialog(), "confirm");
    t.key(Key::Escape);
    assert!(t.ui.get_doc_open() && t.ui.get_doc_dirty());
    // Con il file aperto i tasti non toccano l'elenco.
    t.ctrl("z");
    t.key(Key::Delete);
    assert_eq!(t.tree(), ["1 Impianto", "2 Tetto"]);
    t.key(Key::Escape);
    t.key(Key::Return);
    assert!(!t.ui.get_doc_open());

    std::fs::write(file("note.md"), &md).unwrap();
    double(&mut t, "Apri prova.py");
    t.shot("70-codice");
    // Tema scuro, inglese, testo grande.
    t.key(Key::Escape);
    for (k, v) in [("theme", "2"), ("lang", "1")] {
        t.ui.invoke_set_opt(k.into(), v.into());
    }
    t.ui.invoke_act("chart-fold".into(), 0, "".into());
    t.shot("72-scuro-barra");
    t.ui.invoke_act("file-open".into(), 0, "".into());
    t.shot("73-scuro-anteprima");
    t.key(Key::Escape);
    for (k, v) in [("theme", "1"), ("lang", "0")] {
        t.ui.invoke_set_opt(k.into(), v.into());
    }
    t.ui.invoke_act("file-open".into(), 1, "".into());
    t.key(Key::Escape);
    assert!(!t.ui.get_doc_open());
    // Un programma non parte da solo.
    double(&mut t, "Apri gioco.exe");
    assert_eq!((t.ui.get_doc_open(), t.ui.get_dialog().as_str()), (false, "confirm"));
    t.shot("71-programma");
    t.key(Key::Escape);
    double(&mut t, "Apri manca.txt");
    assert!(t.ui.get_message_error() && t.msg().contains("non trovato"), "{}", t.msg());
    assert_eq!(Db::open(&path).unwrap().node(1).unwrap().files, files, "l'elenco allegati non cambia");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Tempi con file grandi, vicino al limite. Si lancia a parte.
#[test]
#[ignore]
fn huge_attachments_speed() {
    let dir = std::env::temp_dir().join(format!("planner-ui-{}-file-grandi", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (md, py, small) = (dir.join("g.md"), dir.join("g.py"), dir.join("p.md"));
    std::fs::write(&small, "Una riga qualunque di testo da modificare.\n".repeat(3400)).unwrap();
    std::fs::write(&md, "## Sezione\n\nTesto **grasso** di prova, abbastanza lungo da andare a capo.\n\n- voce uno\n- voce due\n\n```py\nx = 1\n```\n\n".repeat(15_000)).unwrap();
    std::fs::write(&py, "def funzione(x):  # commento\n    return x + 1\n".repeat(40_000)).unwrap();
    println!("md {} KB, py {} KB", md.metadata().unwrap().len() / 1024, py.metadata().unwrap().len() / 1024);
    let files = format!("{}\n{}\n{}", md.display(), py.display(), small.display());
    let (mut t, _) = open("grandi", (1700, 1025), 1.0, |db| {
        db.create_project("Casa", "x").unwrap();
        db.apply(1, &format!("add root \"A\"\nset n1 files={}", quote(&files)), ApplyOpts { actor: "x", agent: false, base_rev: None, dry_run: false }).unwrap();
    });
    t.pick("A");
    for (i, n) in ["md", "py", "146 KB"].iter().enumerate() {
        let mut time = |t: &mut T, what: &str, f: &mut dyn FnMut(&mut T)| {
            let i = Instant::now();
            f(t);
            t.pump(0);
            println!("{n} {what}: {} ms", i.elapsed().as_millis());
        };
        time(&mut t, "apre", &mut |t| t.ui.invoke_act("file-open".into(), i as i32, "".into()));
        assert!(t.ui.get_doc_open(), "non aperto: {} ({} allegati)", t.msg(), t.ui.get_files().row_count());
        for k in 0..3 {
            time(&mut t, &format!("rotella {k}"), &mut |t| t.send(E::PointerScrolled { position: LogicalPosition::new(850.0, 500.0), delta_x: 0.0, delta_y: -400.0 }));
        }
        assert_eq!(t.ui.get_doc_locked(), i < 2);
        if i < 2 {
            t.ui.invoke_act("doc-drop".into(), 0, "".into());
            continue;
        }
        time(&mut t, "modifica", &mut |t| t.ui.set_doc_editing(true));
        time(&mut t, "un tasto", &mut |t| t.send(E::KeyPressed { text: "a".into() }));
        time(&mut t, "un altro tasto", &mut |t| t.send(E::KeyPressed { text: "b".into() }));
        t.ui.invoke_act("doc-drop".into(), 0, "".into());
    }
    let _ = std::fs::remove_dir_all(&dir);
}
