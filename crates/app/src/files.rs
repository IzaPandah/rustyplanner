//! Allegati: quali si aprono nel planner, quali con Windows, e il file di testo aperto.
use crate::markdown::{self, Block, Colors, Kind};
use crate::theme::Look;
use crate::{App, Att, DocRow, bad, model, s, win};
use planner_core::*;
use slint::{Model, ModelNotify, ModelRc, ModelTracker, StyledText};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// Oltre, si apre con il programma di Windows.
const TEXT_MAX: u64 = 2_000_000;
/// Oltre, si legge soltanto: l'editor di Slint ricalcola tutto il testo a ogni tasto (misurato: circa 1 secondo per MB).
const EDIT_MAX: usize = 150_000;
/// Documenti e immagini, che non eseguono nulla. Per tutto il resto si chiede: il percorso può averlo scritto un'AI.
const HARMLESS: &str = " pdf png jpg jpeg gif bmp webp tif tiff ico psd ai duf fbx glb stl 3mf docx xlsx pptx odt ods mp3 wav ogg flac flp mp4 mkv avi mov webm zip 7z rar ";

/// File di testo aperto nel planner.
pub struct Doc {
    pub path: PathBuf,
    /// Contenuto come letto o salvato l'ultima volta, con gli a capo di Unix.
    disk: String,
    crlf: bool,
    bom: bool,
    /// Si legge soltanto: troppo grande, oppure salvarlo ne cambierebbe altre parti.
    pub locked: bool,
    rows: Rc<Rows>,
}

fn ext(p: &Path) -> String {
    p.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}
pub fn attachment(path: &str) -> Att {
    let p = Path::new(path);
    let name = p.file_name().map_or(path.to_string(), |n| n.to_string_lossy().into_owned());
    let dir = p.parent().map_or(String::new(), |d| d.display().to_string());
    Att { path: s(path), name: s(name), dir: s(dir) }
}

/// Testo, a capo Windows, segno iniziale, sola lettura. `None` se non è testo.
fn decode(b: &[u8]) -> Option<(String, bool, bool, bool)> {
    if let [0xFF, 0xFE, r @ ..] = b {
        let v: Vec<u16> = r.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        return Some((String::from_utf16_lossy(&v).replace("\r\n", "\n"), true, false, true));
    }
    if b.contains(&0) {
        return None;
    }
    let bom = b.starts_with(&[0xEF, 0xBB, 0xBF]);
    let body = if bom { &b[3..] } else { b };
    let (t, locked) = match std::str::from_utf8(body) {
        Ok(t) => (t.to_string(), false),
        Err(_) => (String::from_utf8_lossy(body).into_owned(), true),
    };
    let crlf = t.contains("\r\n");
    // A capo misti: salvando si cambierebbero righe mai toccate.
    let mixed = t.contains('\r') && (t.matches('\r').count() != t.matches("\r\n").count() || t.matches('\n').count() != t.matches("\r\n").count());
    Some((t.replace("\r\n", "\n").replace('\r', "\n"), crlf, bom, locked || mixed))
}
fn encode(t: &str, crlf: bool, bom: bool) -> Vec<u8> {
    let t = if crlf { t.replace('\n', "\r\n") } else { t.into() };
    let mut v = if bom { vec![0xEF, 0xBB, 0xBF] } else { vec![] };
    v.extend(t.as_bytes());
    v
}

/// Blocchi dell'anteprima, trasformati in righe solo quando servono a schermo.
#[derive(Default)]
struct Rows {
    blocks: Vec<Block>,
    /// Blocco e riga di codice al suo interno.
    at: Vec<(usize, usize)>,
    dir: PathBuf,
    notify: ModelNotify,
}
impl Rows {
    fn new(blocks: Vec<Block>, dir: PathBuf) -> Rows {
        let at = blocks.iter().enumerate().flat_map(|(i, b)| (0..if b.kind == Kind::Code { b.cells.len().max(1) } else { 1 }).map(move |k| (i, k))).collect();
        Rows { blocks, at, dir, notify: Default::default() }
    }
}
fn styled(t: &str) -> StyledText {
    StyledText::from_markdown(t).unwrap_or_else(|_| StyledText::from_plain_text(t))
}
impl Model for Rows {
    type Data = DocRow;
    fn row_count(&self) -> usize {
        self.at.len()
    }
    fn row_data(&self, i: usize) -> Option<DocRow> {
        let &(n, k) = self.at.get(i)?;
        let b = &self.blocks[n];
        let code = b.kind == Kind::Code;
        let table = |j: Option<usize>| j.and_then(|j| self.blocks.get(j)).is_some_and(|x| x.kind == Kind::Row);
        Some(DocRow {
            kind: match b.kind {
                Kind::Text => 0,
                Kind::Heading => 1,
                Kind::Item => 2,
                Kind::Code => 3,
                Kind::Row => 4,
                Kind::Rule => 5,
                Kind::Image => 6,
            },
            level: b.level as i32,
            marker: s(&b.marker),
            quote: b.quote.min(8) as i32,
            text: styled(match (code, b.kind == Kind::Heading) {
                (true, _) => b.cells.get(k).map_or("", |x| x).to_string(),
                (_, true) => format!("**{}**", b.text),
                _ => b.text.clone(),
            }.as_str()),
            cells: if code { ModelRc::default() } else { model(b.cells.iter().map(|c| styled(c)).collect()) },
            first: if code { k == 0 } else { b.level == 1 || !table(n.checked_sub(1)) },
            last: if code { k + 1 >= b.cells.len() } else { !table(Some(n + 1)) },
            lang: s(&b.lang),
            line: (b.line + k) as i32,
            picture: if b.kind == Kind::Image { self.picture(&b.source) } else { Default::default() },
        })
    }
    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}
impl Rows {
    /// Solo immagini su questo PC: l'app non apre connessioni di rete.
    fn picture(&self, source: &str) -> slint::Image {
        let p = self.dir.join(source.replace("%20", " "));
        let net = source.contains("://") || source.starts_with("//") || source.starts_with("\\\\");
        if net || !std::fs::metadata(&p).is_ok_and(|m| m.is_file() && m.len() < 20_000_000) {
            return Default::default();
        }
        slint::Image::load_from_path(&p).unwrap_or_default()
    }
}

impl App {
    /// Doppio clic su un allegato.
    pub fn open_attachment(&mut self, i: usize) -> Result<()> {
        let Some(a) = self.ui().get_files().row_data(i) else { return Ok(()) };
        let path = PathBuf::from(a.path.replace('/', "\\"));
        let Ok(m) = std::fs::metadata(&path) else { return bad(tr!("file non trovato: {}", path.display())) };
        if m.is_dir() {
            return crate::settings::show_folder(&path);
        }
        if m.len() <= TEXT_MAX && !HARMLESS.contains(&format!(" {} ", ext(&path))) {
            let b = std::fs::read(&path).map_err(|e| Error::Msg(tr!("non riesco a leggere il file: {}", e)))?;
            if let Some((disk, crlf, bom, locked)) = decode(&b) {
                let big = disk.len() > EDIT_MAX;
                let locked = locked || big;
                let ui = self.ui();
                self.doc = Some(Doc { path, disk: disk.clone(), crlf, bom, locked, rows: Default::default() });
                ui.set_doc_name(a.name);
                ui.set_doc_path(a.path);
                ui.set_doc_locked(locked);
                ui.set_doc_note(s(if big { tr!("Sola lettura: il file è grande. Per modificarlo aprilo con il programma di Windows, dal pulsante in alto.") } else if locked { tr!("Sola lettura: codifica o a capo che, salvando, cambierebbero parti del file che non hai toccato.") } else { String::new() }));
                ui.set_doc_text(s(disk));
                ui.set_doc_editing(false);
                self.doc_edited();
                self.doc_preview();
                ui.set_doc_open(true);
                return Ok(());
            }
        }
        self.open_outside(&path, false)
    }

    pub fn open_outside(&mut self, path: &Path, sure: bool) -> Result<()> {
        if !sure && !HARMLESS.contains(&format!(" {} ", ext(path))) {
            self.confirm(tr!("Aprire «{}» con Windows?", path.file_name().unwrap_or_default().to_string_lossy()),
                tr!("Potrebbe essere un programma, e l'allegato può averlo aggiunto un'AI. Aprilo solo se lo riconosci: {}", path.display()), "outside");
            self.pending = Some(("outside".into(), 0, path.display().to_string()));
            return Ok(());
        }
        win::open(&path.display().to_string()).map_err(|e| Error::Msg(tr!("non riesco ad aprire il file: {}", e)))
    }

    /// Confronta con il disco e rifà i numeri di riga.
    fn doc_edited(&mut self) {
        let ui = self.ui();
        let Some(d) = &self.doc else { return };
        let text = ui.get_doc_text();
        ui.set_doc_dirty(text != d.disk.as_str());
        let n = text.matches('\n').count() + 1;
        if ui.get_doc_numbers().matches('\n').count() + 1 != n || ui.get_doc_numbers().is_empty() {
            ui.set_doc_numbers(s((1..=n).map(|i| i.to_string()).collect::<Vec<_>>().join("\n")));
        }
    }

    pub fn doc_preview(&mut self) {
        let ui = self.ui();
        let dark = Look::chosen(&self.prefs, ui.get_sys_dark()).dark;
        let c = if dark {
            Colors { keyword: 0xc792ea, string: 0x9ad67f, comment: 0x8492a6, number: 0xf3a56b, name: 0x7fb4ff }
        } else {
            Colors { keyword: 0x7c3aed, string: 0x15803d, comment: 0x64748b, number: 0xb45309, name: 0x1667d9 }
        };
        let Some(d) = &mut self.doc else { return };
        let text = ui.get_doc_text();
        let e = ext(&d.path);
        let blocks = if matches!(e.as_str(), "md" | "markdown" | "mdown" | "mkd") {
            markdown::blocks(&text, &c)
        } else {
            vec![Block {
                kind: Kind::Code, level: 0, marker: String::new(), quote: 0, text: String::new(), cells: markdown::code(&text, &e, &c), lang: e, source: text.into(), line: 1,
            }]
        };
        d.rows = Rc::new(Rows::new(blocks, d.path.parent().unwrap_or(Path::new("")).into()));
        ui.set_doc_rows(d.rows.clone().into());
    }

    /// Nome del file aperto con modifiche non salvate.
    pub fn doc_unsaved(&self) -> Option<String> {
        let ui = self.ui();
        (self.doc.is_some() && ui.get_doc_dirty()).then(|| ui.get_doc_name().into())
    }

    fn doc_save(&mut self, force: bool) -> Result<()> {
        let ui = self.ui();
        let Some(d) = &mut self.doc else { return Ok(()) };
        if d.locked || !ui.get_doc_dirty() {
            return Ok(());
        }
        if !force {
            let now = std::fs::read(&d.path).ok().and_then(|b| decode(&b)).map(|x| x.0);
            if now.as_ref() != Some(&d.disk) {
                self.confirm(tr!("Sovrascrivere «{}»?", ui.get_doc_name()), tr!("Il file sul disco è cambiato o è stato tolto da quando l'hai aperto. Confermando resta la tua versione."), "doc-force");
                return Ok(());
            }
        }
        let text: String = ui.get_doc_text().into();
        // Scrive sul file com'è, così restano permessi e collegamenti. Se va storto a metà, il testo è ancora nell'editor.
        std::fs::write(&d.path, encode(&text, d.crlf, d.bom)).map_err(|e| Error::Msg(tr!("file non salvato: {}. Il testo è ancora qui", e)))?;
        d.disk = text;
        ui.set_doc_dirty(false);
        self.say(&tr!("File salvato: {}", ui.get_doc_name()), false);
        Ok(())
    }

    fn doc_close(&mut self) {
        let ui = self.ui();
        self.doc = None;
        ui.set_doc_open(false);
        ui.set_doc_dirty(false);
        ui.set_doc_text(s(""));
        ui.set_doc_rows(ModelRc::default());
    }

    /// Comandi del file aperto e azioni confermate.
    pub fn doc_command(&mut self, what: &str, id: i64, text: &str) -> Result<()> {
        match what {
            "doc-edited" => self.doc_edited(),
            "doc-tab" => {
                if id == 0 {
                    self.doc_preview();
                }
            }
            "doc-save" => self.doc_save(false)?,
            "doc-force" => self.doc_save(true)?,
            "doc-close" => match self.doc_unsaved() {
                Some(n) => self.confirm(tr!("Chiudere «{}» senza salvare?", n), tr!("Le modifiche fatte qui al file vanno perse."), "doc-drop"),
                None => self.doc_close(),
            },
            "doc-drop" => self.doc_close(),
            "doc-quit" => {
                self.doc_close();
                self.act("quit", 0, "")?;
            }
            "doc-outside" => {
                if let Some(p) = self.doc.as_ref().map(|d| d.path.clone()) {
                    self.open_outside(&p, false)?;
                }
            }
            "outside" => self.open_outside(Path::new(text), true)?,
            "doc-copy" => {
                let t = self.doc.as_ref().and_then(|d| d.rows.at.get(id as usize).map(|a| d.rows.blocks[a.0].source.clone()));
                if let Some(t) = t {
                    self.ui().invoke_copy_text(s(t));
                    self.say(&tr!("Codice copiato"), false);
                }
            }
            "doc-link" if ["http://", "https://", "mailto:"].iter().any(|x| text.to_lowercase().starts_with(x)) => {
                self.confirm(tr!("Aprire il collegamento?"), clean_line(text), "link");
                self.pending = Some(("link".into(), 0, text.into()));
            }
            "doc-link" => return bad(tr!("si aprono solo i collegamenti a siti e indirizzi email: {}", clean_line(text))),
            "link" => win::open(text).map_err(|e| Error::Msg(tr!("non riesco ad aprire il collegamento: {}", e)))?,
            _ => {}
        }
        Ok(())
    }
}

#[test]
fn text_files_come_back_identical() {
    for b in ["a\nb\n".as_bytes(), b"a\r\nb\r\n", b"\xEF\xBB\xBFx\r\ny", b"", "già 🎉".as_bytes()] {
        let (t, crlf, bom, locked) = decode(b).unwrap();
        assert!(!locked && !t.contains('\r'));
        assert_eq!(encode(&t, crlf, bom), b);
    }
    assert!(decode(b"MZ\0\0").is_none());
    assert!(decode(b"a\r\nb\nc").unwrap().3, "a capo misti: sola lettura");
    assert!(decode(b"citt\xe0").unwrap().3, "non UTF-8: sola lettura");
    assert_eq!(decode(b"\xFF\xFEa\0b\0").unwrap().0, "ab");
    let a = attachment("C:/x/y/nota.md");
    assert_eq!((a.name.as_str(), a.dir.as_str()), ("nota.md", "C:/x/y"));
}
