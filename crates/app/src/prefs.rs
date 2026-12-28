//! Impostazioni di questo PC, in un file di testo accanto al workspace predefinito.
//! Le regole per le AI non sono qui: stanno nel database (`planner_core::AiRules`).
use planner_core::{Error, Result, tr};
use serde_json::{Map, Value, json};
use std::path::PathBuf;

/// Valore iniziale e limiti. Il numero è la categoria, per il ripristino.
enum D {
    B(bool),
    /// Iniziale, minimo, massimo, passo.
    N(i64, i64, i64, i64),
    S(&'static str),
}
use D::*;

const DEFAULTS: &[(&str, usize, D)] = &[
    ("start_view", 0, N(0, 0, 1, 1)),
    ("remember_window", 0, B(true)),
    ("tray", 0, B(true)),
    ("confirm_delete", 0, B(false)),
    ("lang", 0, S("en")),
    ("theme", 1, S("light")),
    ("accent", 1, S("")),
    ("radius", 1, N(1, 0, 2, 1)),
    ("font", 2, S("Segoe UI")),
    ("note_font", 2, S("")),
    ("size", 2, N(13, 10, 18, 1)),
    ("zoom", 2, N(100, 70, 200, 10)),
    ("density", 2, N(1, 0, 2, 1)),
    ("cols", 3, S("state,prio,due,who")),
    ("col_num", 3, B(true)),
    ("col_state", 3, B(true)),
    ("col_prio", 3, B(true)),
    ("col_due", 3, B(true)),
    ("col_who", 3, B(true)),
    ("w_num", 3, N(64, 40, 200, 8)),
    ("w_state", 3, N(160, 110, 500, 10)),
    ("w_prio", 3, N(94, 80, 300, 8)),
    ("w_due", 3, N(92, 80, 300, 8)),
    ("w_who", 3, N(110, 50, 500, 10)),
    ("done", 3, N(0, 0, 3, 1)),
    ("zebra", 3, B(false)),
    ("guides", 3, B(false)),
    ("open_at", 3, N(0, 0, 3, 1)),
    ("double", 3, N(0, 0, 3, 1)),
    ("new_kind", 4, N(0, 0, 4, 1)),
    ("new_prio", 4, N(0, 0, 4, 1)),
    ("new_who", 4, S("")),
    ("new_tags", 4, S("")),
    ("new_top", 4, B(false)),
    ("date", 5, N(0, 0, 2, 1)),
    ("week", 5, N(0, 0, 2, 1)),
    ("soon", 5, N(3, 0, 30, 1)),
    ("notify", 5, B(false)),
    ("charts", 6, S("states,plans,prios,dues")),
    ("show_states", 6, B(true)),
    ("show_plans", 6, B(true)),
    ("show_prios", 6, B(true)),
    ("show_dues", 6, B(true)),
    ("fold_states", 6, B(false)),
    ("fold_plans", 6, B(false)),
    ("fold_prios", 6, B(false)),
    ("fold_dues", 6, B(false)),
    ("charts_below", 6, B(true)),
    ("dues", 6, N(30, 5, 100, 5)),
    ("backup_dir", 9, S("")),
    ("auto_backup", 9, B(false)),
    ("keep", 9, N(10, 1, 50, 1)),
    ("prune", 9, N(3, 0, 3, 1)),
    ("contrast", 10, B(false)),
    ("strong_focus", 10, B(false)),
    ("colorblind", 10, B(false)),
    ("updates", 11, B(false)),
    ("updates_asked", 11, B(false)),
];

fn default(key: &str) -> &'static D {
    DEFAULTS.iter().find(|d| d.0 == key).map(|d| &d.2).unwrap_or_else(|| panic!("impostazione {key}"))
}

#[derive(Default)]
pub struct Prefs {
    path: Option<PathBuf>,
    v: Map<String, Value>,
    /// Avviso da mostrare all'avvio.
    pub warning: String,
}

impl Prefs {
    /// Senza percorso resta in memoria: per le prove.
    pub fn load(path: Option<PathBuf>) -> Prefs {
        let mut p = Prefs { path, ..Default::default() };
        let Some(file) = &p.path else { return p };
        let Ok(text) = std::fs::read(file) else { return p };
        match serde_json::from_slice(&text) {
            Ok(Value::Object(v)) => {
                p.v = v;
                // Nella 0.1.0 la lingua iniziale era l'italiano e non veniva scritta: chi la usava la ritrova.
                if file.file_name().is_some_and(|n| n == "impostazioni.json") && !p.v.contains_key("lang") {
                    p.v.insert("lang".into(), "it".into());
                }
            }
            _ => {
                // Non si butta: può contenere temi e modelli scritti a mano.
                let _ = std::fs::rename(file, file.with_extension("damaged.json"));
                p.warning = tr!("Il file delle impostazioni era illeggibile: l'ho messo da parte e uso quelle iniziali.");
            }
        }
        p
    }

    pub fn save(&self) -> Result<()> {
        let Some(file) = &self.path else { return Ok(()) };
        let tmp = file.with_extension("partial");
        let text = serde_json::to_string_pretty(&self.v).expect("json");
        std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, file)).map_err(|e| Error::Msg(tr!("impostazioni non salvate: {}", e)))
    }

    pub fn on(&self, key: &str) -> bool {
        let B(d) = default(key) else { panic!("{key} non è sì/no") };
        self.v.get(key).and_then(Value::as_bool).unwrap_or(*d)
    }
    pub fn num(&self, key: &str) -> i64 {
        let N(d, lo, hi, _) = default(key) else { panic!("{key} non è un numero") };
        self.v.get(key).and_then(Value::as_i64).map_or(*d, |n| n.clamp(*lo, *hi))
    }
    pub fn text(&self, key: &str) -> String {
        let S(d) = default(key) else { panic!("{key} non è un testo") };
        self.v.get(key).and_then(Value::as_str).unwrap_or(d).into()
    }
    /// Elenco ordinato: sempre completo e senza doppioni, qualunque cosa ci sia nel file.
    pub fn order(&self, key: &str) -> Vec<&'static str> {
        let S(all) = default(key) else { panic!("{key} non è un elenco") };
        let mut out: Vec<&'static str> = vec![];
        for x in self.text(key).split(',') {
            if let Some(k) = all.split(',').find(|k| *k == x && !out.contains(k)) {
                out.push(k);
            }
        }
        out.extend(all.split(',').filter(|k| !out.contains(k)).collect::<Vec<_>>());
        out
    }
    pub fn shift(&mut self, key: &str, item: &str, up: bool) {
        let mut v = self.order(key);
        if let Some(i) = v.iter().position(|x| *x == item) {
            let j = if up { i.saturating_sub(1) } else { (i + 1).min(v.len() - 1) };
            v.swap(i, j);
        }
        self.set(key, v.join(","));
    }
    /// Mette `item` al posto `at` tra gli altri.
    pub fn place(&mut self, key: &str, item: &str, at: usize) {
        let mut v = self.order(key);
        if let Some(i) = v.iter().position(|x| *x == item) {
            let x = v.remove(i);
            v.insert(at.min(v.len()), x);
        }
        self.set(key, v.join(","));
    }
    pub fn range(key: &str) -> (i64, i64) {
        let N(_, lo, hi, _) = default(key) else { panic!("{key} non è un numero") };
        (*lo, *hi)
    }
    pub fn step(&mut self, key: &str, up: bool) {
        let N(_, _, _, by) = default(key) else { return };
        let n = self.num(key) + if up { *by } else { -by };
        self.set(key, n);
        let n = self.num(key);
        self.set(key, n);
    }
    pub fn set(&mut self, key: &str, v: impl Into<Value>) {
        self.v.insert(key.into(), v.into());
    }
    pub fn raw(&self, key: &str) -> &Value {
        self.v.get(key).unwrap_or(&Value::Null)
    }
    pub fn object(&mut self, key: &str) -> &mut Map<String, Value> {
        self.v.get_mut(key).and_then(Value::as_object_mut).expect("oggetto")
    }
    pub fn list(&self, key: &str) -> Vec<Value> {
        self.raw(key).as_array().cloned().unwrap_or_default()
    }
    pub fn known(key: &str) -> bool {
        DEFAULTS.iter().any(|d| d.0 == key)
    }
    pub fn is_switch(key: &str) -> bool {
        DEFAULTS.iter().any(|d| d.0 == key && matches!(d.2, B(_)))
    }
    pub fn is_number(key: &str) -> bool {
        DEFAULTS.iter().any(|d| d.0 == key && matches!(d.2, N(..)))
    }

    /// Riporta ai valori iniziali una categoria, o tutte. Temi e modelli creati restano.
    pub fn reset(&mut self, cat: Option<usize>) {
        for (k, c, _) in DEFAULTS {
            if cat.is_none_or(|x| x == *c) {
                self.v.remove(*k);
            }
        }
        if cat.is_none_or(|x| x == 8) {
            self.v.remove("keys");
        }
    }

    pub fn export(&self) -> String {
        let mut v = self.v.clone();
        // Cose di questo PC, inutili altrove.
        for k in ["window", "places", "backup_dir", "update_day"] {
            v.remove(k);
        }
        serde_json::to_string_pretty(&json!({"planner": "settings", "values": v})).expect("json")
    }

    /// Entrano solo voci conosciute e del tipo giusto.
    pub fn import(&mut self, text: &str) -> Result<usize> {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        // `impostazioni` e `valori` sono i nomi della 0.1.0.
        let (Some("settings" | "impostazioni"), Some(new)) = (v["planner"].as_str(), v["values"].as_object().or(v["valori"].as_object())) else {
            return Err(Error::Msg(tr!("il file non contiene impostazioni del planner")));
        };
        let mut n = 0;
        for (k, x) in new {
            let ok = match DEFAULTS.iter().find(|d| d.0 == k).map(|d| &d.2) {
                Some(B(_)) => x.is_boolean(),
                Some(N(..)) => x.is_i64(),
                Some(S(_)) => x.as_str().is_some_and(|s| s.len() < 300),
                None => (matches!(k.as_str(), "themes" | "templates") && x.is_array()) || (k == "keys" && x.is_object()),
            };
            if ok && k != "backup_dir" {
                self.v.insert(k.clone(), x.clone());
                n += 1;
            }
        }
        Ok(n)
    }
}

#[test]
fn bad_values_do_no_harm() {
    let mut p = Prefs::default();
    for (k, v) in [("size", json!(9999)), ("zoom", json!("x")), ("zebra", json!(3)), ("cols", json!("due,due,boh"))] {
        p.set(k, v);
    }
    assert_eq!((p.num("size"), p.num("zoom"), p.on("zebra")), (18, 100, false));
    assert_eq!(p.order("cols"), ["due", "state", "prio", "who"]);
    p.shift("cols", "who", true);
    p.shift("cols", "due", true);
    assert_eq!(p.order("cols"), ["due", "state", "who", "prio"]);
    p.place("cols", "due", 2);
    assert_eq!(p.order("cols"), ["state", "who", "due", "prio"]);
    p.place("cols", "due", 9);
    p.place("cols", "prio", 0);
    assert_eq!(p.order("cols"), ["prio", "state", "who", "due"]);
    // Le impostazioni della 0.1.0 senza lingua restano in italiano, quelle nuove nascono in inglese.
    let dir = std::env::temp_dir().join(format!("planner-prefs-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, lang) in [("impostazioni.json", "it"), ("settings.json", "en")] {
        std::fs::write(dir.join(name), "{}").unwrap();
        assert_eq!(Prefs::load(Some(dir.join(name))).text("lang"), lang);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    let mut q = Prefs::default();
    assert!(q.import("{}").is_err());
    // `zoom` e `zebra` qui sopra sono del tipo sbagliato: entrano solo gli altri due.
    assert_eq!(q.import(&p.export()).unwrap(), 2);
    assert_eq!(q.import(r#"{"planner":"impostazioni","valori":{"size":16,"zebra":"x","boh":1,"backup_dir":"C:/"}}"#).unwrap(), 1);
    assert_eq!((q.num("size"), q.text("backup_dir").as_str()), (16, ""));
    q.step("size", true);
    q.reset(Some(1));
    assert_eq!(q.num("size"), 17);
    q.reset(None);
    assert_eq!(q.num("size"), 13);
}
