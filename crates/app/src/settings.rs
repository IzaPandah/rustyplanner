//! La pagina Impostazioni: quali voci ci sono e cosa fa ognuna.
use crate::prefs::Prefs;
use crate::theme::{self, ACCENTS, COLORS, Look};
use crate::{App, Cat, Opt, bad, date_hint, keys, model, s, sync, win};
use planner_core::*;
use serde_json::json;
use slint::{Color, ComponentHandle, ModelRc, SharedString};
use std::path::{Path, PathBuf};

pub const AI: usize = 7;
const PRUNE: [u32; 4] = [30, 90, 180, 365];
const TEMPLATE_MAX: usize = 2000;

/// Pezzi di stato che servono solo alla pagina.
#[derive(Default)]
pub struct Page {
    pub cat: usize,
    /// Vista da cui si è arrivati.
    pub back: String,
    /// Colore o scorciatoia che si sta cambiando.
    pub open: String,
    /// Elenchi già mostrati: rifarli chiuderebbe le tendine aperte.
    lists: std::collections::HashMap<String, (Vec<String>, ModelRc<SharedString>)>,
    fonts: Vec<String>,
}

pub fn cat_names() -> [String; 12] {
    [tr!("Generale"), tr!("Aspetto e temi"), tr!("Testo e dimensioni"), tr!("Elenco attività"), tr!("Nuove attività"), tr!("Date e scadenze"),
        tr!("Dashboard"), tr!("AI e permessi"), tr!("Scorciatoie"), tr!("Dati e backup"), tr!("Accessibilità"), tr!("Informazioni")]
}
const CAT_COLORS: [u32; 12] = [0x64748b, 0xdb2777, 0x2563eb, 0x0891b2, 0x16a34a, 0xdc2626, 0xea580c, 0x7c3aed, 0x475569, 0x0f766e, 0x1d4ed8, 0x64748b];

fn col_name(k: &str) -> String {
    match k {
        "num" => tr!("Numero"),
        "state" => tr!("Stato"),
        "prio" => tr!("Priorità"),
        "due" => tr!("Scadenza"),
        _ => tr!("Assegnato"),
    }
}
pub fn chart_name(k: &str) -> String {
    match k {
        "states" => tr!("Avanzamento progetto"),
        "plans" => tr!("Riepilogo piani"),
        "prios" => tr!("Attività per priorità"),
        _ => tr!("Scadenze"),
    }
}
pub fn prio_names() -> Vec<String> {
    vec![tr!("Nessuna"), tr!("Bassa"), tr!("Media"), tr!("Alta"), tr!("Critica")]
}

struct List<'a> {
    page: &'a mut Page,
    out: Vec<Opt>,
}

impl List<'_> {
    fn add(&mut self, kind: &str, key: &str, title: String, hint: String) -> &mut Opt {
        self.out.push(Opt { kind: s(kind), key: s(key), title: s(title), hint: s(hint), enabled: true, index: -1, ..Default::default() });
        self.out.last_mut().expect("appena aggiunta")
    }
    fn head(&mut self, title: String) {
        self.add("head", "", title, String::new());
    }
    fn long(&mut self, text: String) {
        self.add("long", "", text, String::new());
    }
    fn info(&mut self, title: String, value: String) {
        self.add("info", "", title, String::new()).value = s(value);
    }
    fn switch(&mut self, p: &Prefs, key: &str, title: String, hint: String) {
        self.add("switch", key, title, hint).on = p.on(key);
    }
    fn options(&mut self, key: &str, v: Vec<String>) -> ModelRc<SharedString> {
        let e = self.page.lists.entry(key.into()).or_default();
        if e.0 != v {
            *e = (v.clone(), model(v.iter().map(s).collect()));
        }
        e.1.clone()
    }
    fn combo(&mut self, key: &str, title: String, hint: String, v: Vec<String>, index: usize) {
        let list = self.options(key, v);
        let o = self.add("combo", key, title, hint);
        (o.list, o.index) = (list, index as i32);
    }
    fn buttons(&mut self, key: &str, title: String, hint: String, v: Vec<String>) {
        let list = self.options(key, v);
        self.add("buttons", key, title, hint).list = list;
    }
    fn step(&mut self, p: &Prefs, key: &str, title: String, hint: String, unit: &str) {
        self.add("step", key, title, hint).value = s(format!("{}{unit}", p.num(key)));
    }
}

fn bytes(n: u64) -> String {
    if n < 1_000_000 { format!("{} KB", n.div_ceil(1000)) } else { format!("{:.1} MB", n as f64 / 1e6) }
}

impl App {
    /// Voci di una categoria.
    fn options(&mut self, cat: usize, page: &mut Page) -> Result<Vec<Opt>> {
        let p = &self.prefs;
        let no = String::new;
        let mut l = List { page, out: vec![] };
        match cat {
            0 => {
                l.head(tr!("All'avvio"));
                let ps = self.db.projects()?;
                let start = self.place()["start"].as_i64().unwrap_or(0);
                let names = std::iter::once(tr!("L'ultimo usato")).chain(ps.iter().map(|p| p.name.clone())).collect();
                l.combo("start", tr!("Progetto da aprire"), no(), names, ps.iter().position(|p| p.id == start).map_or(0, |i| i + 1));
                l.combo("start_view", tr!("Vista iniziale"), no(), vec![tr!("Attività"), tr!("Dashboard")], p.num("start_view") as usize);
                l.switch(p, "remember_window", tr!("Ricorda posizione e dimensione della finestra"), no());
                l.add("switch", "autostart", tr!("Apri il planner con Windows"), no()).on = win::autostart("LocalPlanner");
                l.head(tr!("Uso"));
                l.switch(p, "tray", tr!("La X nasconde il planner accanto all'orologio"), tr!("Per chiudere davvero: tasto destro sull'icona, poi Esci."));
                l.switch(p, "confirm_delete", tr!("Chiedi conferma prima di eliminare"), tr!("Anche senza, l'eliminazione si annulla sempre."));
                l.combo("lang", tr!("Lingua"), tr!("Vale anche per le risposte date alle AI."), vec!["Italiano".into(), "English".into()], (p.text("lang") == "en") as usize);
            }
            1 => {
                let custom = theme::custom(p);
                let now = p.text("theme");
                let mut names = vec![tr!("Come Windows"), tr!("Chiaro"), tr!("Scuro")];
                names.extend(custom.iter().map(|c| c.0.clone()));
                let mine = custom.iter().position(|c| now.strip_prefix("custom:") == Some(&c.0));
                let i = mine.map_or(match now.as_str() { "system" => 0, "dark" => 2, _ => 1 }, |i| i + 3);
                l.head(tr!("Tema"));
                l.combo("theme", tr!("Tema"), no(), names, i);
                let accent = p.text("accent");
                let o = l.add("swatches", "accent_pick", tr!("Colore principale"), no());
                o.index = ACCENTS.iter().position(|a| theme::hex(*a) == accent).map_or(-1, |i| i as i32);
                l.buttons("accent_reset", tr!("Colore del tema"), tr!("Torna al colore principale previsto dal tema."), vec![tr!("Usa quello del tema")]);
                l.out.last_mut().unwrap().enabled = !accent.is_empty();
                l.combo("radius", tr!("Angoli"), tr!("I pulsanti e le caselle di serie restano come sono."), vec![tr!("Squadrati"), tr!("Normali"), tr!("Arrotondati")], p.num("radius") as usize);
                l.head(tr!("Anteprima"));
                l.add("preview", "", no(), no());
                let look = Look::chosen(p, self.ui().get_sys_dark());
                for t in look.problems() {
                    l.long(t);
                }
                l.head(tr!("I tuoi temi"));
                if let Some(i) = mine {
                    l.add("text", "theme_name", tr!("Nome del tema"), no()).value = s(&custom[i].0);
                }
                let mut b = vec![tr!("Duplica"), tr!("Importa…"), tr!("Esporta…")];
                if mine.is_some() {
                    b.push(tr!("Elimina"));
                }
                l.buttons("theme_do", tr!("Tema in uso"), tr!("Un tema esportato è un piccolo file da dare ad altri."), b);
                l.head(tr!("Colori"));
                if mine.is_none() {
                    l.long(tr!("I temi di serie non cambiano: al primo colore modificato nasce una copia tua."));
                }
                for (i, c) in COLORS.iter().enumerate() {
                    let key = format!("color:{}", c.0);
                    let open = l.page.open == key;
                    if i == 11 {
                        l.head(tr!("Colori degli stati"));
                    } else if i == 16 {
                        l.head(tr!("Colori delle priorità"));
                    }
                    let o = l.add("color", &key, translate(c.1), no());
                    (o.value, o.tint, o.open) = (s(theme::hex(look.c[i])), Color::from_argb_encoded(0xff00_0000 | look.c[i]), open);
                }
            }
            2 => {
                if l.page.fonts.is_empty() {
                    l.page.fonts = win::fonts();
                }
                let fonts = l.page.fonts.clone();
                let at = |f: String| fonts.iter().position(|x| *x == f);
                l.head(tr!("Caratteri"));
                l.combo("font", tr!("Font dell'interfaccia"), no(), fonts.clone(), at(p.text("font")).unwrap_or(0));
                let with = std::iter::once(tr!("Come il resto")).chain(fonts.iter().cloned()).collect();
                l.combo("note_font", tr!("Font delle descrizioni"), no(), with, at(p.text("note_font")).map_or(0, |i| i + 1));
                l.step(p, "size", tr!("Dimensione del testo"), no(), "");
                l.head(tr!("Dimensioni"));
                l.step(p, "zoom", tr!("Zoom di tutta l'interfaccia"), no(), "%");
                l.combo("density", tr!("Righe dell'elenco"), no(), vec![tr!("Compatte"), tr!("Normali"), tr!("Comode")], p.num("density") as usize);
            }
            3 => {
                l.head(tr!("Colonne"));
                l.long(tr!("Interruttore: mostra la colonna. − e +: larghezza. Frecce: ordine."));
                for k in std::iter::once("num").chain(p.order("cols")) {
                    let on = p.on(&format!("col_{k}"));
                    let o = l.add("column", &format!("col:{k}"), col_name(k), no());
                    (o.on, o.moves, o.value) = (on, k != "num", s(p.num(&format!("w_{k}")).to_string()));
                }
                l.head(tr!("Aspetto delle righe"));
                l.combo("done", tr!("Attività finite"), no(), vec![tr!("Normali"), tr!("Sbiadite"), tr!("Barrate"), tr!("Nascoste")], p.num("done") as usize);
                l.switch(p, "zebra", tr!("Righe alternate"), no());
                l.switch(p, "guides", tr!("Linee guida dell'albero"), no());
                l.head(tr!("Comportamento"));
                l.combo("open_at", tr!("Quando apri un progetto"), no(), vec![tr!("Primo livello aperto"), tr!("Tutto chiuso"), tr!("Tutto aperto"), tr!("Come l'avevi lasciato")], p.num("open_at") as usize);
                l.combo("double", tr!("Doppio clic su una riga"), no(), vec![tr!("Rinomina"), tr!("Apri o chiudi il gruppo"), tr!("Segna come fatta"), tr!("Niente")], p.num("double") as usize);
            }
            4 => {
                l.head(tr!("Valori iniziali"));
                l.long(tr!("Valgono per le attività che crei tu, non per quelle delle AI."));
                l.combo("new_kind", tr!("Tipo"), no(), slint::Model::iter(&self.ui().global::<crate::Theme>().get_kind()).map(String::from).collect(), p.num("new_kind") as usize);
                l.combo("new_prio", tr!("Priorità"), no(), prio_names(), p.num("new_prio") as usize);
                l.add("text", "new_who", tr!("Assegnato a"), no()).value = s(p.text("new_who"));
                l.add("text", "new_tags", tr!("Tag"), tr!("Separati da virgola.")).value = s(p.text("new_tags").replace(',', ", "));
                l.combo("new_top", tr!("Posizione"), tr!("Se c'è una riga selezionata, la nuova va sempre subito sotto."), vec![tr!("In fondo"), tr!("In cima")], p.on("new_top") as usize);
                l.head(tr!("Modelli di progetto"));
                l.long(tr!("Un modello conserva attività, tipi, priorità, tag e descrizioni. Si sceglie quando crei un progetto."));
                if self.pid != 0 {
                    let name = self.db.project(self.pid)?.name;
                    l.buttons("template_new", tr!("Modello da «{}»", name), no(), vec![tr!("Salva come modello")]);
                }
                for (i, t) in p.list("templates").iter().enumerate() {
                    let n = t["ops"].as_str().unwrap_or("").lines().count();
                    l.buttons(&format!("template:{i}"), clean_line(t["name"].as_str().unwrap_or("?")), tr!("{} attività", n), vec![tr!("Elimina")]);
                }
            }
            5 => {
                l.head(tr!("Date"));
                l.combo("date", tr!("Formato della data"), no(), (0..3).map(date_hint).collect(), p.num("date") as usize);
                l.combo("week", tr!("La settimana inizia di"), no(), vec![tr!("Lunedì"), tr!("Domenica"), tr!("Sabato")], p.num("week") as usize);
                l.head(tr!("Scadenze"));
                l.step(p, "soon", tr!("Segnala le attività in scadenza"), tr!("Giorni prima della scadenza. La data diventa arancione."), "");
                l.switch(p, "notify", tr!("Notifiche di Windows"), tr!("Una al giorno con ciò che scade o è scaduto. Solo mentre il planner è aperto."));
            }
            6 => {
                l.head(tr!("Riquadri"));
                for k in p.order("charts") {
                    let o = l.add("switch", &format!("chart:{k}"), chart_name(k), no());
                    (o.on, o.moves) = (p.on(&format!("show_{k}")), true);
                }
                l.head(tr!("Opzioni"));
                l.switch(p, "charts_below", tr!("Riquadri anche sotto l'elenco"), tr!("Se la finestra è abbastanza alta."));
                l.step(p, "dues", tr!("Scadenze mostrate"), no(), "");
            }
            AI => {
                l.head(tr!("Stato"));
                l.add("status", "", self.mcp.1.clone(), self.mcp.2.clone());
                l.long(tr!("Verde: un'AI è collegata. Blu: sta lavorando. Arancione: l'ultima richiesta è fallita. Rosso: nessuna AI collegata, o accesso spento."));
                let r = self.db.ai_rules()?;
                l.head(tr!("Permessi in questo workspace"));
                l.combo("ai_access", tr!("Le AI possono"), no(), vec![tr!("Leggere e proporre"), tr!("Solo leggere"), tr!("Niente (spento)")], match r.access { Access::Full => 0, Access::Read => 1, Access::Off => 2 });
                let o = l.add("step", "ai_adds", tr!("Voci nuove senza chiedere"), tr!("Per ogni richiesta. Con 0 serve sempre il tuo sì."));
                (o.value, o.enabled) = (s(r.adds.to_string()), r.access == Access::Full);
                l.add("lock", "", tr!("Modificare ed eliminare"), tr!("Serve sempre il tuo sì. Questa regola non si può spegnere."));
                let ps = self.db.projects()?;
                if !ps.is_empty() {
                    l.head(tr!("Progetti che le AI possono vedere"));
                }
                for x in ps {
                    l.add("switch", &format!("see:{}", x.id), x.name.clone(), no()).on = r.sees(x.id);
                }
                l.head(tr!("Collega un'AI"));
                l.long(tr!("Copia questo testo nel file mcp.json di LM Studio, o nella configurazione MCP del tuo client. L'AI lavora anche con questa finestra chiusa."));
                l.add("code", "", tr!("Configurazione"), no());
                l.long(tr!("Opzioni da aggiungere in args: \"--read-only\" toglie le modifiche, \"--project\", \"P1\" limita l'AI a un solo progetto. Con un modello cloud, ciò che l'AI legge viene inviato al suo fornitore."));
            }
            8 => {
                for menu in [true, false] {
                    l.head(if menu { tr!("Ovunque") } else { tr!("Nell'elenco delle attività") });
                    for (i, a) in keys::ACTIONS.iter().enumerate().filter(|a| a.1.3 == menu) {
                        let key = format!("key:{}", a.0);
                        let open = l.page.open == key;
                        let o = l.add("key", &key, translate(a.1), no());
                        (o.value, o.on, o.open) = (s(keys::show(&keys::current(p, i))), keys::changed(p, i), open);
                    }
                }
                l.long(tr!("Fisse: frecce per muoversi, aprire e chiudere i gruppi; Esc per annullare un trascinamento o una modifica."));
            }
            9 => {
                l.head(tr!("Workspace"));
                l.add("info", "", tr!("File"), self.db.path().display().to_string());
                l.info(tr!("Dimensione"), bytes(self.db.size()));
                l.buttons("data_do", tr!("Azioni"), no(), vec![tr!("Apri la cartella"), tr!("Apri un altro…"), tr!("Controlla"), tr!("Compatta")]);
                l.head(tr!("Backup"));
                l.add("info", "", tr!("Cartella"), self.backup_dir().display().to_string());
                l.buttons("backup_do", tr!("Azioni"), no(), vec![tr!("Fai un backup adesso"), tr!("Cambia cartella…"), tr!("Apri la cartella")]);
                l.switch(p, "auto_backup", tr!("Backup automatico"), tr!("Al massimo uno al giorno, quando apri il planner."));
                l.step(p, "keep", tr!("Copie automatiche da tenere"), tr!("Le più vecchie vengono eliminate. I backup fatti da te non si toccano."), "");
                l.head(tr!("Cronologia"));
                let days = PRUNE.map(|d| tr!("{} giorni", d)).to_vec();
                l.combo("prune", tr!("Modifiche più vecchie di"), no(), days, p.num("prune") as usize);
                l.buttons("prune_do", tr!("Alleggerisci la cronologia"), tr!("Le attività restano; quelle vecchie modifiche non si potranno più annullare. Prima viene fatto un backup."), vec![tr!("Elimina le vecchie…")]);
            }
            10 => {
                l.head(tr!("Vista"));
                l.switch(p, "contrast", tr!("Contrasto alto"), tr!("Testo e linee più netti, con qualunque tema."));
                l.switch(p, "strong_focus", tr!("Bordo sulla riga selezionata"), no());
                l.switch(p, "colorblind", tr!("Colori per daltonici"), tr!("Blu e arancione al posto di verde e rosso. Ogni stato ha comunque la sua icona."));
                l.long(tr!("Per ingrandire tutto usa lo zoom in Testo e dimensioni."));
            }
            _ => {
                l.head("RustyPlanner".into());
                l.info(tr!("Versione"), env!("CARGO_PKG_VERSION").into());
                l.switch(p, "updates", tr!("Cerca aggiornamenti"), tr!("Una volta al giorno chiede a GitHub se c'è una versione nuova. Non invia nulla dei tuoi progetti."));
                l.buttons("update_do", tr!("Aggiornamenti"), no(), vec![tr!("Controlla adesso")]);
                l.info(tr!("Dati"), tr!("Restano in un file sul tuo PC. L'app si collega a internet solo per gli aggiornamenti."));
                l.buttons("about", tr!("Licenze"), no(), vec![tr!("Mostra")]);
                l.head(tr!("Impostazioni"));
                l.buttons("prefs_do", tr!("Copia delle impostazioni"), tr!("Con temi, modelli e scorciatoie. I permessi delle AI non sono compresi."), vec![tr!("Esporta…"), tr!("Importa…")]);
                l.buttons("reset_all", tr!("Ripristina tutto"), tr!("Progetti, temi, modelli e permessi delle AI non si toccano."), vec![tr!("Ripristina…")]);
            }
        }
        if cat != 11 {
            l.head(String::new());
            l.buttons(&format!("reset:{cat}"), tr!("Valori iniziali"), no(), vec![tr!("Ripristina questa categoria…")]);
        }
        Ok(l.out)
    }

    pub fn refresh_settings(&mut self) -> Result<()> {
        let ui = self.ui();
        if ui.get_view() != "settings" {
            return Ok(());
        }
        let q = clean_line(&ui.get_opt_query()).trim().to_lowercase();
        let mut page = std::mem::take(&mut self.page);
        let r = (|| {
            if q.is_empty() {
                return self.options(page.cat, &mut page);
            }
            let mut out: Vec<Opt> = vec![];
            for (i, name) in cat_names().into_iter().enumerate() {
                let whole = name.to_lowercase().contains(&q);
                let hits: Vec<Opt> = self.options(i, &mut page)?.into_iter().filter(|o| {
                    !matches!(o.kind.as_str(), "head" | "long" | "preview") && !o.key.starts_with("reset:")
                        && (whole || format!("{} {}", o.title, o.hint).to_lowercase().contains(&q))
                }).collect();
                if !hits.is_empty() {
                    out.push(Opt { kind: s("head"), title: s(name), ..Default::default() });
                    out.extend(hits);
                }
            }
            Ok(out)
        })();
        self.page = page;
        let mut v = r?;
        // Le voci tra un titolo e l'altro formano una scheda.
        let card: Vec<bool> = v.iter().map(|o| o.kind != "head" && o.kind != "long").collect();
        for i in 0..v.len() {
            v[i].first = card[i] && (i == 0 || !card[i - 1]);
            v[i].last = card[i] && !card.get(i + 1).copied().unwrap_or(false);
        }
        let shown = (q, self.page.cat);
        if self.opts_of != shown {
            // Pagina nuova: si riparte da un elenco vuoto, così nessun controllo eredita il precedente.
            self.opts.set_vec(vec![]);
            self.opts = Default::default();
            ui.set_opts(self.opts.clone().into());
            self.opts_of = shown;
        }
        sync(&self.opts, v);
        ui.set_cat(self.page.cat as i32);
        Ok(())
    }

    pub fn refresh_cats(&self) {
        let v = cat_names().into_iter().zip(CAT_COLORS).map(|(t, c)| Cat { title: s(t), color: Color::from_argb_encoded(0xff00_0000 | c) });
        self.ui().set_cats(model(v.collect()));
    }

    pub fn backup_dir(&self) -> PathBuf {
        let d = self.prefs.text("backup_dir");
        if d.is_empty() { self.db.path().with_file_name("backup") } else { d.into() }
    }

    pub fn confirm(&mut self, title: String, text: String, what: &str) {
        let ui = self.ui();
        self.pending = Some((what.into(), 0, String::new()));
        ui.set_dlg_name(s(title));
        ui.set_dlg_note(s(text));
        ui.set_dialog(s("confirm"));
    }

    /// Una voce della pagina è stata toccata.
    pub fn set_opt(&mut self, key: &str, v: &str) -> Result<()> {
        self.say(&tr!("Pronto"), false);
        let n: usize = v.parse().unwrap_or(0);
        let (head, tail) = key.split_once(':').unwrap_or((key, ""));
        match head {
            "start" => {
                let id = if n == 0 { 0 } else { self.db.projects()?.get(n - 1).map_or(0, |p| p.id) };
                self.place_mut().insert("start".into(), id.into());
            }
            "autostart" => win::set_autostart("LocalPlanner", v == "on").map_err(|e| Error::Msg(tr!("avvio con Windows: {}", e)))?,
            "lang" => {
                let code = LANGS[n.min(1)];
                self.prefs.set("lang", code);
                self.apply_lang();
            }
            "theme" => {
                let t = match n {
                    0 => "system".into(),
                    1 => "light".into(),
                    2 => "dark".into(),
                    n => format!("custom:{}", theme::custom(&self.prefs).get(n - 3).map_or(String::new(), |c| c.0.clone())),
                };
                self.prefs.set("theme", t);
            }
            "accent_pick" => self.prefs.set("accent", theme::hex(ACCENTS[n.min(7)])),
            "updates" => self.update_choice(v == "on")?,
            "update_do" => {
                self.update_check(true);
                return Ok(());
            }
            "accent_reset" => self.prefs.set("accent", ""),
            "color" => return self.set_color(key, tail, v),
            "theme_name" => {
                let name: String = clean_line(v).trim().chars().take(40).collect();
                let mut all = theme::custom(&self.prefs);
                let old = self.prefs.text("theme");
                if name.is_empty() || all.iter().any(|c| c.0 == name && old != format!("custom:{name}")) {
                    self.opts_of.1 = usize::MAX;
                    return bad(tr!("serve un nome che non sia già usato"));
                }
                if let Some(c) = all.iter_mut().find(|c| old == format!("custom:{}", c.0)) {
                    c.0 = name.clone();
                    theme::save_custom(&mut self.prefs, &all);
                    self.prefs.set("theme", format!("custom:{name}"));
                }
            }
            "theme_do" => match n {
                0 => {
                    let look = Look::chosen(&self.prefs, self.ui().get_sys_dark());
                    self.new_theme(&tr!("Il mio tema"), look);
                }
                1 => return self.ask("theme-in"),
                2 => return self.ask("theme-out"),
                _ => {
                    let name = self.prefs.text("theme").replacen("custom:", "", 1);
                    self.confirm(tr!("Eliminare il tema «{}»?", name), tr!("Non si può annullare. Se vuoi tenerne una copia, prima esportalo."), "theme-del");
                }
            },
            "font" => {
                if let Some(f) = self.page.fonts.get(n).cloned() {
                    self.prefs.set("font", f);
                }
            }
            "note_font" => {
                let f = if n == 0 { String::new() } else { self.page.fonts.get(n - 1).cloned().unwrap_or_default() };
                self.prefs.set("note_font", f);
            }
            "col" if matches!(v, "up" | "down") => self.prefs.shift("cols", tail, v == "up"),
            "col" if matches!(v, "+" | "-") => self.prefs.step(&format!("w_{tail}"), v == "+"),
            "col" => self.prefs.set(&format!("col_{tail}"), v == "on"),
            "chart" if matches!(v, "up" | "down") => self.prefs.shift("charts", tail, v == "up"),
            "chart" => self.prefs.set(&format!("show_{tail}"), v == "on"),
            "new_who" => self.prefs.set("new_who", clean_line(v).trim().chars().take(200).collect::<String>()),
            "new_tags" => {
                let t: Vec<String> = clean_line(v).split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
                self.prefs.set("new_tags", t.join(",").chars().take(200).collect::<String>());
            }
            "new_top" => self.prefs.set("new_top", n == 1),
            "template_new" => {
                let (name, ops) = self.template()?;
                let mut all = self.prefs.list("templates");
                all.push(json!({"name": name, "ops": ops}));
                self.prefs.set("templates", all);
                self.say(&tr!("Modello salvato: {}", name), false);
            }
            "template" => {
                let name = self.prefs.list("templates").get(tail.parse::<usize>().unwrap_or(0)).and_then(|t| t["name"].as_str().map(clean_line)).unwrap_or_default();
                self.confirm(tr!("Eliminare il modello «{}»?", name), tr!("I progetti già creati non cambiano."), "template-del");
                self.pending = Some(("template-del".into(), tail.parse().unwrap_or(0), String::new()));
            }
            "ai_access" => self.db.set_setting("ai_access", ["full", "read", "off"][n.min(2)])?,
            "ai_adds" => {
                let now = self.db.ai_rules()?.adds;
                let new = if v == "+" { now + 5 } else { now.saturating_sub(5) };
                self.db.set_setting("ai_adds", &new.min(AGENT_MAX_NODES).to_string())?;
            }
            "see" => {
                let id: i64 = tail.parse().unwrap_or(0);
                let mut h = self.db.ai_rules()?.hidden;
                h.retain(|x| *x != id);
                if v == "off" {
                    h.push(id);
                }
                self.db.set_setting("ai_hidden", &h.iter().map(i64::to_string).collect::<Vec<_>>().join(","))?;
            }
            "key" => match v {
                "open" => self.page.open = key.into(),
                "close" if self.page.open == key => self.page.open.clear(),
                "reset" => keys::set(&mut self.prefs, tail, None)?,
                _ => return Ok(()),
            },
            "data_do" => match n {
                0 => return show_folder(self.db.path().parent().unwrap_or(Path::new("."))),
                1 => return self.ask("open"),
                2 => {
                    let v = self.db.check()?;
                    if !v.is_empty() {
                        return bad(tr!("il file ha dei problemi: {}. Apri un backup", v.join("; ")));
                    }
                    self.say(&tr!("Controllo finito: il file è sano"), false);
                }
                _ => {
                    let before = self.db.size();
                    self.db.compact()?;
                    self.say(&tr!("Compattato: da {} a {}", bytes(before), bytes(self.db.size())), false);
                }
            },
            "backup_do" => match n {
                0 => {
                    let f = self.backup_now()?;
                    self.say(&tr!("Backup creato: {}", f.display()), false);
                }
                1 => return self.ask("backup-dir"),
                _ => {
                    let d = self.backup_dir();
                    if !d.is_dir() {
                        return bad(tr!("la cartella non c'è ancora: nasce col primo backup"));
                    }
                    return show_folder(&d);
                }
            },
            "prune_do" => {
                let days = PRUNE[self.prefs.num("prune") as usize];
                let n = self.db.old_history(days, false)?;
                if n == 0 {
                    self.say(&tr!("Nessuna modifica più vecchia di {} giorni", days), false);
                } else {
                    self.confirm(tr!("Eliminare le vecchie modifiche ({})?", n), tr!("Spariscono dalla cronologia di tutti i progetti e non si potranno più annullare. Le attività restano. Prima viene creato un backup."), "prune");
                }
            }
            "about" => self.ui().set_dialog(s("about")),
            "prefs_do" => return self.ask(if n == 0 { "prefs-out" } else { "prefs-in" }),
            "reset_all" => self.confirm(tr!("Ripristinare tutte le impostazioni?"), tr!("Tornano i valori iniziali. Progetti, temi, modelli e permessi delle AI non si toccano."), "reset"),
            "reset" => {
                let cat: usize = tail.parse().unwrap_or(0);
                let extra = if cat == AI { tr!("Le AI potranno leggere tutti i progetti e aggiungere fino a 50 voci senza chiedere.") } else { tr!("Le altre categorie non cambiano.") };
                self.confirm(tr!("Ripristinare «{}»?", cat_names()[cat.min(11)]), extra, "reset");
                self.pending = Some(("reset".into(), cat as i64 + 1, String::new()));
            }
            _ if Prefs::is_switch(key) => self.prefs.set(key, v == "on"),
            _ if Prefs::is_number(key) && matches!(v, "+" | "-") => self.prefs.step(key, v == "+"),
            _ if Prefs::is_number(key) => self.prefs.set(key, n),
            _ => return Ok(()),
        }
        self.prefs.save()?;
        self.restyle();
        if key == "notify" {
            self.notified.clear();
            self.notify_due()?;
        }
        Ok(())
    }

    fn set_color(&mut self, key: &str, k: &str, v: &str) -> Result<()> {
        if v == "open" {
            let open = self.page.open == key;
            let ui = self.ui();
            let g = ui.global::<crate::Theme>();
            if g.get_wheel().size().width == 0 {
                g.set_wheel(theme::wheel());
            }
            self.page.open = if open { String::new() } else { key.into() };
            return Ok(());
        }
        let new = match v.strip_prefix("hsv ") {
            Some(x) => theme::from_hsv(x).ok_or_else(|| Error::Msg(tr!("colore non valido: {} (esempio: #1667d9)", x)))?,
            None => theme::parse_hex(v).inspect_err(|_| self.opts_of.1 = usize::MAX)?,
        };
        let mut look = Look::chosen(&self.prefs, self.ui().get_sys_dark());
        let now = self.prefs.text("theme");
        if !now.starts_with("custom:") {
            look.put(k, new);
            self.new_theme(&tr!("Il mio tema"), look);
        } else {
            look.put(k, new);
            let mut all = theme::custom(&self.prefs);
            if let Some(c) = all.iter_mut().find(|c| now == format!("custom:{}", c.0)) {
                c.1 = look;
            }
            theme::save_custom(&mut self.prefs, &all);
            // Il colore principale scelto a parte è ormai nel tema.
            self.prefs.set("accent", "");
        }
        self.prefs.save()?;
        self.restyle();
        Ok(())
    }

    pub fn new_theme(&mut self, name: &str, look: Look) {
        let mut all = theme::custom(&self.prefs);
        let free = (1..).map(|i| if i == 1 { name.to_string() } else { format!("{name} {i}") }).find(|n| !all.iter().any(|c| c.0 == *n)).expect("numeri infiniti");
        all.push((free.clone(), look));
        theme::save_custom(&mut self.prefs, &all);
        self.prefs.set("theme", format!("custom:{free}"));
        self.prefs.set("accent", "");
    }

    /// Azioni confermate nella finestra di dialogo o con un file scelto.
    pub fn settings_command(&mut self, what: &str, id: i64, path: &str) -> Result<()> {
        let read = |p: &str| -> Result<String> {
            let failed = |e: std::io::Error| Error::Msg(tr!("non riesco a leggere il file: {}", e));
            if std::fs::metadata(p).map_err(failed)?.len() > 20_000_000 {
                return bad(tr!("il file è troppo grande"));
            }
            std::fs::read_to_string(p).map_err(failed)
        };
        let write = |p: &str, t: String| std::fs::write(p, t).map_err(|e| Error::Msg(tr!("esportazione: {}", e)));
        match what {
            "theme-del" => {
                let now = self.prefs.text("theme");
                let mut all = theme::custom(&self.prefs);
                all.retain(|c| now != format!("custom:{}", c.0));
                theme::save_custom(&mut self.prefs, &all);
                self.prefs.set("theme", "light");
            }
            "theme-in" => {
                let v: serde_json::Value = serde_json::from_str(&read(path)?).unwrap_or_default();
                let Some((name, look)) = Look::from_json(&v) else { return bad(tr!("il file non contiene un tema del planner")) };
                self.new_theme(&name, look);
                self.say(&tr!("Tema importato: {}", name), false);
            }
            "theme-out" => {
                let look = Look::chosen(&self.prefs, self.ui().get_sys_dark());
                write(path, serde_json::to_string_pretty(&look.to_json(&self.theme_name())).expect("json"))?;
                self.say(&tr!("Esportato: {}", path), false);
                return Ok(());
            }
            "prefs-out" => {
                write(path, self.prefs.export())?;
                self.say(&tr!("Esportato: {}", path), false);
                return Ok(());
            }
            "prefs-in" => {
                let n = self.prefs.import(&read(path)?)?;
                self.db.set_setting("lang", &self.prefs.text("lang"))?;
                self.say(&tr!("Impostazioni importate: {}", n), false);
            }
            "backup-dir" => self.prefs.set("backup_dir", path),
            "template-del" => {
                let mut all = self.prefs.list("templates");
                if (id as usize) < all.len() {
                    all.remove(id as usize);
                }
                self.prefs.set("templates", all);
            }
            "prune" => {
                let f = self.backup_now()?;
                let n = self.db.old_history(PRUNE[self.prefs.num("prune") as usize], true)?;
                self.say(&tr!("Vecchie modifiche eliminate: {}. Backup: {}", n, f.display()), false);
            }
            "reset" => {
                let cat = (id > 0).then(|| id as usize - 1);
                if cat == Some(AI) {
                    for (k, v) in [("ai_access", "full"), ("ai_adds", "50"), ("ai_hidden", "")] {
                        self.db.set_setting(k, v)?;
                    }
                }
                self.prefs.reset(cat);
                self.opts_of.1 = usize::MAX;
                self.say(&tr!("Valori iniziali ripristinati"), false);
            }
            _ => return Ok(()),
        }
        self.prefs.save()?;
        self.apply_lang();
        self.restyle();
        Ok(())
    }

    pub fn theme_name(&self) -> String {
        match self.prefs.text("theme").as_str() {
            "dark" => tr!("Scuro"),
            t => t.strip_prefix("custom:").map_or(tr!("Chiaro"), String::from),
        }
    }

    /// Le finestre di Windows si aprono fuori da qui: l'app adesso è occupata.
    fn ask(&self, what: &str) -> Result<()> {
        let what = what.to_string();
        slint::Timer::single_shot(std::time::Duration::ZERO, move || crate::ask_file(what));
        Ok(())
    }

    pub fn backup_now(&self) -> Result<PathBuf> {
        let dir = self.backup_dir();
        std::fs::create_dir_all(&dir).map_err(|e| Error::Msg(tr!("cartella {}: {}", dir.display(), e)))?;
        let to = dir.join(format!("planner-backup-{}.db", self.db.stamp()?));
        self.db.backup(&to)?;
        Ok(to)
    }

    /// Il progetto aperto come operazioni, senza stati, date e persone.
    fn template(&self) -> Result<(String, String)> {
        let (mut ops, mut n) = (String::new(), 0);
        self.db.walk(self.pid, None, usize::MAX, &mut |_, k| {
            n += 1;
            if n > TEMPLATE_MAX {
                return bad(tr!("progetto troppo grande per un modello: massimo {} attività", TEMPLATE_MAX));
            }
            let parent = k.parent_id.map_or("root".into(), |p| format!("$n{p}"));
            ops += &format!("add {parent} {} as $n{} kind={} prio={}", quote(&k.title), k.id, k.kind, PRIO[k.prio]);
            for (f, v) in [("tags", k.tags.clone()), ("note", self.db.note(k.id)?)] {
                if !v.is_empty() {
                    ops += &format!(" {f}={}", quote(&v));
                }
            }
            ops.push('\n');
            Ok(())
        })?;
        if n == 0 {
            return bad(tr!("il progetto è vuoto"));
        }
        Ok((self.db.project(self.pid)?.name, ops))
    }
}

pub fn show_folder(dir: &Path) -> Result<()> {
    #[cfg(windows)]
    std::process::Command::new("explorer.exe").arg(dir).spawn().map_err(|e| Error::Msg(tr!("Esplora file: {}", e)))?;
    let _ = dir;
    Ok(())
}

/// Un backup automatico è in corso: per uscire si aspetta che finisca.
pub static SAVING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Backup del giorno in un altro filo, per non rallentare l'avvio. Toglie solo le proprie copie più vecchie.
pub fn auto_backup(db: PathBuf, dir: PathBuf, keep: usize) -> Result<Option<PathBuf>> {
    let stem = db.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let prefix = format!("{stem}-auto-");
    let mine = || -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(&dir).into_iter().flatten().flatten().map(|f| f.path())
            .filter(|f| {
                let n = f.file_name().unwrap_or_default().to_string_lossy().into_owned();
                n.strip_prefix(&prefix).and_then(|x| x.strip_suffix(".db")).is_some_and(|x| x.len() == 17 && x.chars().all(|c| c.is_ascii_digit() || c == '-'))
            }).collect();
        v.sort();
        v
    };
    let d = Db::open(&db)?;
    let today = d.today()?;
    let done = mine().iter().any(|f| f.to_string_lossy().contains(&format!("{prefix}{today}")));
    let mut made = None;
    if !done {
        std::fs::create_dir_all(&dir).map_err(|e| Error::Msg(tr!("cartella {}: {}", dir.display(), e)))?;
        let to = dir.join(format!("{prefix}{}.db", d.stamp()?));
        d.backup(&to)?;
        made = Some(to);
    }
    let all = mine();
    for old in &all[..all.len().saturating_sub(keep.max(1))] {
        let _ = std::fs::remove_file(old);
    }
    Ok(made)
}

#[test]
fn auto_backup_removes_only_its_own() {
    let dir = std::env::temp_dir().join(format!("planner-auto-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let (db, to) = (dir.join("t.db"), dir.join("b"));
    drop(Db::open(&db).unwrap());
    std::fs::create_dir_all(&to).unwrap();
    for f in ["t-auto-2020-01-01-101010.db", "t-auto-2020-01-02-101010.db", "t-auto-importante.db", "planner-backup-2020-01-01-101010.db", "altro-auto-2020-01-01-101010.db"] {
        std::fs::write(to.join(f), "x").unwrap();
    }
    assert!(auto_backup(db.clone(), to.clone(), 2).unwrap().is_some());
    assert!(auto_backup(db, to.clone(), 2).unwrap().is_none(), "uno al giorno");
    let left: Vec<String> = std::fs::read_dir(&to).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(left.len(), 5, "{left:?}");
    assert!(!left.contains(&"t-auto-2020-01-01-101010.db".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}
