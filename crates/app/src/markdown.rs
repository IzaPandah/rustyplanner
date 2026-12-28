//! Da un file Markdown ai blocchi da mostrare, e colori per i pezzi di codice.
//! Il testo dei blocchi è nel sottoinsieme che `slint::StyledText::from_markdown` capisce.

use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};

/// Colori 0xRRGGBB per il codice; cambiano col tema.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub keyword: u32,
    pub string: u32,
    pub comment: u32,
    pub number: u32,
    /// Nomi di funzioni, tipi, chiavi.
    pub name: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    /// `level` da 1 a 6.
    Heading,
    /// `level` è il rientro da 0, `marker` è "•", "3.", "☐" o "☑"; vuoto se continua la voce di sopra.
    Item,
    /// `lang` è il linguaggio scritto dall'autore, `source` il codice senza colori, `cells` le righe colorate.
    Code,
    /// Una riga di tabella: `cells`; `level` 1 per l'intestazione.
    Row,
    Rule,
    /// `text` è la descrizione, `source` il percorso o indirizzo.
    Image,
}

/// Per `Code`, `Rule` e `Image` il `level` dice dentro quanti elenchi si trovano (0 = nessuno).
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    pub kind: Kind,
    pub level: u8,
    pub marker: String,
    /// Quante citazioni (`>`) lo contengono.
    pub quote: u8,
    pub text: String,
    pub cells: Vec<String>,
    pub lang: String,
    pub source: String,
    /// Riga del file da cui viene, da 1. Per il codice è la prima riga di codice, non il recinto.
    pub line: usize,
}

/// Oltre questi cambi di stile il resto della riga resta semplice: il motore di testo di Slint
/// va in panic sopra 65535 stili per paragrafo, e molto prima diventa lento.
const MAX_STYLES: usize = 2000;
const NBSP: char = '\u{a0}';

// ---------------------------------------------------------------- testo protetto

#[derive(Clone, Copy, PartialEq)]
enum At {
    Start,
    Digits,
    Mid,
}

/// Scrive testo che Slint non può scambiare per Markdown.
struct Out {
    s: String,
    at: At,
    /// Appena chiuso uno stile: il prossimo carattere deve contare come punteggiatura.
    closed: bool,
}

fn entity(s: &mut String, c: char) {
    s.push_str("&#");
    s.push_str(&(c as u32).to_string());
    s.push(';');
}

impl Out {
    fn new() -> Self {
        Out { s: String::new(), at: At::Start, closed: false }
    }

    fn text(&mut self, t: &str) {
        for c in t.chars() {
            self.char(c);
        }
    }

    fn char(&mut self, c: char) {
        // Slint usa questo carattere come segnaposto e darebbe errore.
        let c = if c == '\u{e541}' { '\u{fffd}' } else { c };
        if std::mem::take(&mut self.closed) && !c.is_whitespace() && !c.is_control() && !c.is_ascii_punctuation() {
            self.at = At::Mid;
            return entity(&mut self.s, c);
        }
        let start = self.at;
        if start == At::Mid && c.is_ascii_alphanumeric() {
            return self.s.push(c);
        }
        self.at = At::Mid;
        match c {
            '\n' => {
                if start == At::Start {
                    self.s.push(NBSP);
                }
                self.s.push('\n');
                self.at = At::Start;
            }
            '\t' | ' ' => {
                let space = if start == At::Start { NBSP } else { ' ' };
                for _ in 0..if c == '\t' { 4 } else { 1 } {
                    self.s.push(space);
                }
                if start == At::Start {
                    self.at = At::Start;
                }
            }
            c if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') => self.s.push(if start == At::Start { NBSP } else { ' ' }),
            '`' => self.s.push_str("&#96;"),
            '\\' | '*' | '_' | '[' | ']' | '<' | '>' | '&' | '~' | '!' => {
                self.s.push('\\');
                self.s.push(c);
            }
            '#' | '+' | '-' | '=' if start == At::Start => {
                self.s.push('\\');
                self.s.push(c);
            }
            '.' | ')' if start == At::Digits => {
                self.s.push('\\');
                self.s.push(c);
            }
            c => {
                if c.is_ascii_digit() && start != At::Mid {
                    self.at = At::Digits;
                }
                self.s.push(c);
            }
        }
    }

    /// Prima di aprire uno stile: una lettera attaccata lo renderebbe asterischi veri.
    fn open(&mut self, delim: &str) {
        if let Some(c) = self.s.chars().next_back()
            && !c.is_whitespace()
            && !c.is_ascii_punctuation()
        {
            self.s.pop();
            entity(&mut self.s, c);
        }
        self.s.push_str(delim);
        self.at = At::Mid;
        self.closed = false;
    }

    fn close(&mut self, delim: &str) {
        self.s.push_str(delim);
        self.closed = true;
    }
}

// ---------------------------------------------------------------- testo con stili

const BOLD: u8 = 1;
const ITALIC: u8 = 2;
const STRIKE: u8 = 4;
const CODE: u8 = 8;
const STYLES: [(u8, &str); 3] = [(BOLD, "**"), (ITALIC, "_"), (STRIKE, "~~")];

#[derive(Clone, Copy, PartialEq)]
struct Style {
    flags: u8,
    /// Indice in `links`.
    link: Option<usize>,
}
const PLAIN: Style = Style { flags: 0, link: None };

fn blank(c: char) -> bool {
    c.is_whitespace() || c.is_control()
}

#[derive(Default)]
struct Runs {
    list: Vec<(String, Style)>,
}

impl Runs {
    fn push(&mut self, t: &str, style: Style) {
        match self.list.last_mut() {
            Some((last, s)) if *s == style => last.push_str(t),
            _ => self.list.push((t.into(), style)),
        }
    }

    fn is_blank(&self) -> bool {
        self.list.iter().all(|(t, _)| t.chars().all(blank))
    }

    fn render(&mut self, links: &[String]) -> String {
        // Pezzi (testo, stile, spazio?): gli spazi ai bordi escono dagli stili, che altrimenti non si aprono.
        let list = std::mem::take(&mut self.list);
        let mut parts: Vec<(&str, Style, bool)> = Vec::with_capacity(list.len());
        for (t, style) in &list {
            if style.flags & CODE != 0 {
                parts.push((t, *style, false));
                continue;
            }
            let rest = t.trim_start_matches(blank);
            let core = rest.trim_end_matches(blank);
            for (t, space) in [(&t[..t.len() - rest.len()], true), (core, false), (&rest[core.len()..], true)] {
                if !t.is_empty() {
                    parts.push((t, *style, space));
                }
            }
        }
        let first = parts.iter().position(|p| !p.2).unwrap_or(parts.len());
        let last = parts.iter().rposition(|p| !p.2).map_or(first, |i| i + 1);
        let parts = &mut parts[first..last];
        // Uno spazio tiene solo gli stili in comune fra il testo prima e quello dopo.
        let mut before = 0;
        for p in parts.iter_mut() {
            if p.2 {
                p.1 = Style { flags: before, link: None };
            } else {
                before = p.1.flags & !CODE;
            }
        }
        let mut after = 0;
        for p in parts.iter_mut().rev() {
            if p.2 {
                // Solo quelli che restano aperti: chi sta dentro uno stile che cambia si chiude e si riapre.
                let same = STYLES.iter().take_while(|s| p.1.flags & s.0 == after & s.0).fold(0, |all, s| all | s.0);
                p.1.flags &= same;
            } else {
                after = p.1.flags & !CODE;
            }
        }

        let mut out = Out::new();
        let mut open: Vec<(u8, &str)> = Vec::new();
        let mut styles = 0;
        for (t, style, _) in parts.iter() {
            let style = if styles > MAX_STYLES { PLAIN } else { *style };
            let keep = open.iter().take_while(|o| style.flags & o.0 != 0).count();
            // Se manca uno stile più esterno, quelli dentro si chiudono e si riaprono.
            let wanted = STYLES.iter().filter(|s| style.flags & s.0 != 0);
            let same = open[..keep].iter().zip(wanted.clone()).take_while(|(a, b)| a.0 == b.0).count();
            for (_, d) in open.drain(same..).rev() {
                out.close(d);
            }
            for s in wanted.skip(same) {
                out.open(s.1);
                open.push(*s);
                styles += 1;
            }
            let url = style.link.map(|i| &links[i]).filter(|u| !u.is_empty());
            if url.is_some() {
                out.open("[");
                styles += 1;
            }
            if style.flags & CODE != 0 {
                code_span(&mut out, t);
                styles += 1;
            } else if url.is_none() && style.link.is_none() {
                styles += bare_links(&mut out, t, MAX_STYLES.saturating_sub(styles));
            } else {
                out.text(t);
            }
            if let Some(url) = url {
                close_link(&mut out, url);
            }
        }
        for (_, d) in open.iter().rev() {
            out.close(d);
        }
        out.s
    }
}

fn close_link(out: &mut Out, url: &str) {
    out.s.push_str("](<");
    for c in url.chars() {
        match c {
            '\\' | '<' | '>' | '&' => {
                out.s.push('\\');
                out.s.push(c);
            }
            '\u{e541}' => out.s.push('\u{fffd}'),
            c if c.is_control() => {}
            c => out.s.push(c),
        }
    }
    out.close(">)");
}

fn code_span(out: &mut Out, t: &str) {
    let t: String = t
        .chars()
        .map(|c| match c {
            '\u{e541}' => '\u{fffd}',
            '\u{2028}' | '\u{2029}' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let (mut longest, mut run) = (0, 0);
    for b in t.bytes() {
        run = if b == b'`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    let edge = |c: Option<char>| matches!(c, Some('`' | ' '));
    let pad = !t.trim_matches(' ').is_empty() && (edge(t.chars().next()) || edge(t.chars().next_back()));
    out.open(&fence);
    if pad {
        out.s.push(' ');
    }
    out.s.push_str(&t);
    if pad {
        out.s.push(' ');
    }
    out.close(&fence);
}

/// Indirizzi scritti senza parentesi (GFM). Restituisce quanti ne ha trovati.
fn bare_links(out: &mut Out, t: &str, max: usize) -> usize {
    let (mut done, mut from, mut found) = (0, 0, 0);
    while found < max && let Some(p) = t[from..].find("://") {
        let colon = from + p;
        from = colon + 3;
        let Some(start) = ["https", "http"].iter().filter(|s| t[done..colon].ends_with(*s)).map(|s| colon - s.len()).next() else { continue };
        if t[done..start].chars().next_back().is_some_and(char::is_alphanumeric) {
            continue;
        }
        let mut end = t[from..].find(|c: char| blank(c) || c == '<').map_or(t.len(), |n| from + n);
        let url = &t[from..end];
        let mut extra = url.matches(')').count() as isize - url.matches('(').count() as isize;
        while let Some(c) = t[from..end].chars().next_back() {
            match c {
                ')' if extra > 0 => extra -= 1,
                '?' | '!' | '.' | ',' | ':' | ';' | '*' | '_' | '~' | '\'' | '"' => {}
                _ => break,
            }
            end -= c.len_utf8();
        }
        if end == from {
            continue;
        }
        out.text(&t[done..start]);
        out.open("[");
        out.text(&t[start..end]);
        close_link(out, &t[start..end]);
        found += 1;
        done = end;
        from = end;
    }
    out.text(&t[done..]);
    found
}

// ---------------------------------------------------------------- blocchi

fn small(n: usize) -> u8 {
    n.min(255) as u8
}

struct Reader<'c> {
    colors: &'c Colors,
    /// Inizio di ogni riga del file.
    starts: Vec<usize>,
    out: Vec<Block>,
    runs: Runs,
    /// Dove comincia il testo in `runs`.
    pos: usize,
    links: Vec<String>,
    link: Vec<usize>,
    bold: usize,
    italic: usize,
    strike: usize,
    lists: Vec<Option<u64>>,
    /// Segno di una voce non ancora scritta, con la sua posizione.
    marker: Option<(String, usize)>,
    quote: usize,
    heading: u8,
}

impl Reader<'_> {
    fn line(&self, pos: usize) -> usize {
        self.starts.partition_point(|s| *s <= pos)
    }

    fn add(&mut self, kind: Kind, level: u8, pos: usize) -> &mut Block {
        let line = self.line(pos);
        self.out.push(Block {
            kind,
            level,
            marker: String::new(),
            quote: small(self.quote),
            text: String::new(),
            cells: vec![],
            lang: String::new(),
            source: String::new(),
            line,
        });
        self.out.last_mut().unwrap()
    }

    /// Un blocco di testo; dentro un elenco è una voce.
    fn add_text(&mut self, text: String, pos: usize) {
        if self.lists.is_empty() {
            self.add(Kind::Text, 0, pos).text = text;
        } else {
            let (marker, pos) = self.marker.take().unwrap_or((String::new(), pos));
            let level = small(self.lists.len() - 1);
            let b = self.add(Kind::Item, level, pos);
            b.text = text;
            b.marker = marker;
        }
    }

    fn flush(&mut self) {
        if self.runs.is_blank() {
            self.runs.list.clear();
            return;
        }
        let text = self.runs.render(&self.links);
        let pos = self.pos;
        if self.heading > 0 {
            self.flush_marker();
            let level = self.heading;
            self.add(Kind::Heading, level, pos).text = text;
        } else {
            self.add_text(text, pos);
        }
    }

    fn flush_marker(&mut self) {
        if let Some((_, pos)) = &self.marker {
            let pos = *pos;
            self.add_text(String::new(), pos);
        }
    }

    /// Prima di un blocco che non è testo.
    fn before_block(&mut self) {
        self.flush();
        self.flush_marker();
    }

    fn push(&mut self, t: &str, code: u8, pos: usize) {
        if self.runs.list.is_empty() {
            self.pos = pos;
        }
        let on = |n: usize, f: u8| if n > 0 { f } else { 0 };
        let flags = on(self.bold, BOLD) | on(self.italic, ITALIC) | on(self.strike, STRIKE) | code;
        self.runs.push(t, Style { flags, link: self.link.last().copied() });
    }

    fn add_code(&mut self, source: String, lang: String, pos: usize) {
        let cells = code(&source, &lang, self.colors);
        let level = small(self.lists.len());
        let b = self.add(Kind::Code, level, pos);
        b.cells = cells;
        b.source = source;
        b.lang = lang;
    }

    fn read(&mut self, md: &str, base: usize) {
        let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        // Codice o HTML in corso: linguaggio, testo, inizio.
        let mut raw: Option<(String, String, Option<usize>)> = None;
        let mut cells: Vec<String> = Vec::new();
        let mut in_table = false;
        // Immagini aperte, e indirizzo della più esterna.
        let mut images = 0;
        let mut image = (String::new(), 0);
        for (event, range) in Parser::new_ext(&md[base..], options).into_offset_iter() {
            let pos = base + range.start;
            match event {
                Event::Start(tag) => match tag {
                    Tag::Heading { level, .. } => {
                        self.before_block();
                        self.heading = level as u8;
                    }
                    Tag::BlockQuote(_) => {
                        self.before_block();
                        self.quote += 1;
                    }
                    Tag::CodeBlock(kind) => {
                        self.before_block();
                        let lang = match &kind {
                            CodeBlockKind::Fenced(info) => info.split([' ', '\t', ',', '{', '}']).find(|w| !w.is_empty()).unwrap_or(""),
                            CodeBlockKind::Indented => "",
                        };
                        raw = Some((lang.into(), String::new(), None));
                    }
                    Tag::HtmlBlock => {
                        self.flush();
                        raw = Some((String::new(), String::new(), None));
                    }
                    Tag::List(first) => {
                        self.before_block();
                        self.lists.push(first);
                    }
                    Tag::Item => {
                        self.flush();
                        let marker = match self.lists.last_mut() {
                            Some(Some(n)) => {
                                let m = format!("{n}.");
                                *n = n.saturating_add(1);
                                m
                            }
                            _ => "•".into(),
                        };
                        self.marker = Some((marker, pos));
                    }
                    Tag::Table(_) => {
                        self.before_block();
                        in_table = true;
                    }
                    Tag::TableHead | Tag::TableRow => cells.clear(),
                    Tag::Strong => self.bold += 1,
                    Tag::Emphasis => self.italic += 1,
                    Tag::Strikethrough => self.strike += 1,
                    Tag::Link { link_type, dest_url, .. } => {
                        let mail = if link_type == LinkType::Email { "mailto:" } else { "" };
                        self.links.push(format!("{mail}{dest_url}"));
                        self.link.push(self.links.len() - 1);
                    }
                    // In una cella non ci stanno altri blocchi: l'immagine diventa un link.
                    Tag::Image { dest_url, .. } if in_table => {
                        self.links.push(dest_url.to_string());
                        self.link.push(self.links.len() - 1);
                    }
                    Tag::Image { dest_url, .. } => {
                        if images == 0 {
                            self.before_block();
                            image = (dest_url.to_string(), pos);
                        }
                        images += 1;
                    }
                    _ => {}
                },
                Event::End(tag) => match tag {
                    TagEnd::Paragraph => self.flush(),
                    TagEnd::Heading(_) => {
                        self.flush();
                        self.heading = 0;
                    }
                    TagEnd::BlockQuote(_) => {
                        self.flush();
                        self.quote -= 1;
                    }
                    TagEnd::CodeBlock => {
                        if let Some((lang, mut text, at)) = raw.take() {
                            if text.ends_with('\n') {
                                text.pop();
                            }
                            self.add_code(text, lang, at.unwrap_or(pos));
                        }
                    }
                    TagEnd::HtmlBlock => {
                        if let Some((_, text, at)) = raw.take() {
                            let mut out = Out::new();
                            out.text(text.trim_end_matches(blank));
                            if !out.s.is_empty() {
                                self.add_text(out.s, at.unwrap_or(pos));
                            }
                        }
                    }
                    TagEnd::List(_) => {
                        self.flush();
                        self.lists.pop();
                    }
                    TagEnd::Item => self.before_block(),
                    TagEnd::Table => in_table = false,
                    TagEnd::TableCell => {
                        cells.push(self.runs.render(&self.links));
                    }
                    TagEnd::TableHead | TagEnd::TableRow => {
                        let cells = std::mem::take(&mut cells);
                        self.add(Kind::Row, (tag == TagEnd::TableHead) as u8, pos).cells = cells;
                    }
                    TagEnd::Strong => self.bold -= 1,
                    TagEnd::Emphasis => self.italic -= 1,
                    TagEnd::Strikethrough => self.strike -= 1,
                    TagEnd::Link => {
                        self.link.pop();
                    }
                    TagEnd::Image if in_table => {
                        self.link.pop();
                    }
                    TagEnd::Image => {
                        images -= 1;
                        if images == 0 {
                            let text = self.runs.render(&self.links);
                            let (source, at) = std::mem::take(&mut image);
                            let level = small(self.lists.len());
                            let b = self.add(Kind::Image, level, at);
                            b.text = text;
                            b.source = source;
                        }
                    }
                    _ => {}
                },
                Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => match &mut raw {
                    Some((_, text, at)) => {
                        at.get_or_insert(pos);
                        text.push_str(&t);
                    }
                    // Un a capo scritto come entità (`&#10;`) resta uno spazio.
                    None if t.contains('\n') => self.push(&t.replace('\n', " "), 0, pos),
                    None => self.push(&t, 0, pos),
                },
                Event::Code(t) => self.push(&t, CODE, pos),
                Event::SoftBreak => self.push(" ", 0, pos),
                Event::HardBreak => self.push("\n", 0, pos),
                Event::Rule => {
                    self.before_block();
                    let level = small(self.lists.len());
                    self.add(Kind::Rule, level, pos);
                }
                Event::TaskListMarker(done) => {
                    if let Some((m, _)) = &mut self.marker {
                        *m = if done { "☑" } else { "☐" }.into();
                    }
                }
                _ => {}
            }
        }
        self.flush();
    }
}

/// Intestazione YAML in cima al file: (inizio del contenuto, fine, inizio del resto).
fn front_matter(md: &str) -> Option<(usize, usize, usize)> {
    let mut lines = md.split_inclusive('\n');
    let first = lines.next().filter(|l| l.trim_end() == "---")?.len();
    let mut at = first;
    for (i, l) in lines.enumerate() {
        if l.trim_end() == "---" && i > 0 {
            return Some((first, at, at + l.len()));
        }
        // La prima riga deve essere `chiave: valore`, se no è una normale riga orizzontale.
        if i == 0 && !l.contains(':') {
            return None;
        }
        at += l.len();
    }
    None
}

pub fn blocks(md: &str, c: &Colors) -> Vec<Block> {
    let md = md.strip_prefix('\u{feff}').unwrap_or(md);
    let mut r = Reader {
        colors: c,
        starts: std::iter::once(0).chain(md.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i + 1)).collect(),
        out: vec![],
        runs: Runs::default(),
        pos: 0,
        links: vec![],
        link: vec![],
        bold: 0,
        italic: 0,
        strike: 0,
        lists: vec![],
        marker: None,
        quote: 0,
        heading: 0,
    };
    let mut base = 0;
    if let Some((from, to, rest)) = front_matter(md) {
        r.add_code(md[from..to].trim_end().replace("\r\n", "\n"), "yaml".into(), from);
        base = rest;
    }
    r.read(md, base);
    r.out
}

// ---------------------------------------------------------------- codice

/// Righe colorate, ognuna completa da sola.
struct Lines {
    done: Vec<String>,
    out: Out,
    styles: usize,
}

impl Lines {
    fn emit(&mut self, t: &str, color: Option<u32>) {
        for (i, line) in t.split('\n').enumerate() {
            if i > 0 {
                self.end_line();
            }
            let core = line.trim_start_matches([' ', '\t']);
            self.out.text(&line[..line.len() - core.len()]);
            if core.is_empty() {
                continue;
            }
            match color {
                Some(c) if self.styles < MAX_STYLES => {
                    self.styles += 1;
                    self.out.s.push_str("<font color=\"#");
                    for shift in [20, 16, 12, 8, 4, 0] {
                        self.out.s.push(char::from_digit(c >> shift & 15, 16).unwrap());
                    }
                    self.out.s.push_str("\">");
                    self.out.text(core);
                    self.out.s.push_str("</font>");
                    self.out.at = At::Mid;
                }
                _ => self.out.text(core),
            }
        }
    }

    fn end_line(&mut self) {
        let out = std::mem::replace(&mut self.out, Out::new());
        self.done.push(if out.s.is_empty() { NBSP.into() } else { out.s });
        self.styles = 0;
    }
}

/// Codice colorato, una voce per ogni riga di `text.split('\n')`. `lang` è il nome o l'estensione
/// del file; se sconosciuto resta senza colori.
pub fn code(text: &str, lang: &str, c: &Colors) -> Vec<String> {
    let clean;
    let text = if text.contains('\r') {
        clean = text.replace("\r\n", "\n").replace('\r', " ");
        &clean
    } else {
        text
    };
    let mut lines = Lines { done: vec![], out: Out::new(), styles: 0 };
    match find_lang(lang) {
        Some(l) if l.markup => markup(text, c, &mut lines),
        Some(l) => lex(text, l, c, &mut lines),
        None => lines.emit(text, None),
    }
    lines.end_line();
    lines.done
}

/// Apertura, chiusura, carattere che protegge (0 = nessuno), su più righe.
type Quote = (&'static str, &'static str, u8, bool);

struct Lang {
    names: &'static [&'static str],
    keywords: &'static [&'static str],
    line: &'static [&'static str],
    block: &'static [(&'static str, &'static str)],
    /// Le più lunghe per prime.
    strings: &'static [Quote],
    /// Parole chiave senza distinguere maiuscole e minuscole.
    ignore_case: bool,
    /// Caratteri in più ammessi nei nomi.
    ident: &'static str,
    /// Il commento vale solo a inizio riga o dopo uno spazio.
    spaced_comment: bool,
    /// Le parole con la maiuscola sono tipi.
    types: bool,
    /// `#parola` è una direttiva.
    directives: bool,
    /// `@parola` è un nome.
    at_names: bool,
    /// `$parola` è un nome.
    dollar: bool,
    /// Segno dopo la chiave a inizio riga (0 = niente chiavi).
    key: u8,
    /// Una stringa seguita da `:` è una chiave.
    string_keys: bool,
    css: bool,
    rust: bool,
    regex: bool,
    markup: bool,
}

const BASE: Lang = Lang {
    names: &[],
    keywords: &[],
    line: &["//"],
    block: &[("/*", "*/")],
    strings: &[("\"", "\"", b'\\', false), ("'", "'", b'\\', false)],
    ignore_case: false,
    ident: "",
    spaced_comment: false,
    types: true,
    directives: false,
    at_names: false,
    dollar: false,
    key: 0,
    string_keys: false,
    css: false,
    rust: false,
    regex: false,
    markup: false,
};

const JS: usize = 0;
const CSS: usize = 1;

#[rustfmt::skip]
static LANGS: &[Lang] = &[
    Lang {
        names: &["js", "javascript", "jsx", "mjs", "cjs", "node", "ts", "typescript", "tsx", "mts", "cts"],
        keywords: &["abstract", "any", "as", "async", "await", "boolean", "break", "case", "catch", "class", "const", "continue", "debugger", "declare", "default", "delete", "do", "else", "enum", "export", "extends", "false", "finally", "for", "from", "function", "get", "if", "implements", "import", "in", "instanceof", "interface", "keyof", "let", "namespace", "never", "new", "null", "number", "of", "private", "protected", "public", "readonly", "return", "satisfies", "set", "static", "string", "super", "switch", "this", "throw", "true", "try", "type", "typeof", "undefined", "unknown", "var", "void", "while", "with", "yield"],
        strings: &[("\"", "\"", b'\\', false), ("'", "'", b'\\', false), ("`", "`", b'\\', true)],
        ident: "$", at_names: true, regex: true, ..BASE
    },
    Lang {
        names: &["css", "scss", "sass", "less"],
        keywords: &["important", "from", "to", "and", "not", "only", "or"],
        spaced_comment: true, ident: "-", types: false, at_names: true, dollar: true, css: true, ..BASE
    },
    Lang {
        names: &["rust", "rs"],
        keywords: &["as", "async", "await", "bool", "box", "break", "char", "const", "continue", "crate", "dyn", "else", "enum", "extern", "f32", "f64", "false", "fn", "for", "i128", "i16", "i32", "i64", "i8", "if", "impl", "in", "isize", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "str", "struct", "super", "trait", "true", "type", "u128", "u16", "u32", "u64", "u8", "union", "unsafe", "use", "usize", "where", "while"],
        strings: &[("\"", "\"", b'\\', true)],
        rust: true, ..BASE
    },
    Lang {
        names: &["python", "py", "pyw", "pyi", "python3", "py3"],
        keywords: &["and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "None", "nonlocal", "not", "or", "pass", "raise", "return", "self", "True", "try", "while", "with", "yield"],
        line: &["#"], block: &[],
        strings: &[("\"\"\"", "\"\"\"", b'\\', true), ("'''", "'''", b'\\', true), ("\"", "\"", b'\\', false), ("'", "'", b'\\', false)],
        at_names: true, ..BASE
    },
    Lang {
        names: &["gdscript", "gd", "godot"],
        keywords: &["and", "as", "assert", "await", "bool", "break", "breakpoint", "class", "class_name", "const", "continue", "elif", "else", "enum", "extends", "false", "float", "for", "func", "get", "if", "in", "int", "is", "match", "not", "null", "or", "pass", "preload", "return", "self", "set", "signal", "static", "super", "true", "var", "void", "when", "while"],
        line: &["#"], block: &[],
        strings: &[("\"\"\"", "\"\"\"", b'\\', true), ("'''", "'''", b'\\', true), ("\"", "\"", b'\\', false), ("'", "'", b'\\', false)],
        at_names: true, dollar: true, ..BASE
    },
    Lang {
        names: &["json", "jsonc", "json5", "jsonl", "webmanifest"],
        keywords: &["true", "false", "null"],
        types: false, string_keys: true, ..BASE
    },
    Lang { names: &["html", "htm", "xhtml", "xml", "svg", "xaml", "vue", "svelte", "csproj", "plist"], markup: true, ..BASE },
    Lang {
        names: &["c", "h", "cpp", "c++", "cc", "cxx", "hpp", "hh", "hxx", "ino", "arduino"],
        keywords: &["alignas", "alignof", "auto", "bool", "break", "case", "catch", "char", "class", "concept", "const", "consteval", "constexpr", "const_cast", "continue", "co_await", "co_return", "co_yield", "decltype", "default", "delete", "do", "double", "dynamic_cast", "else", "enum", "explicit", "extern", "false", "final", "float", "for", "friend", "goto", "if", "inline", "int", "long", "mutable", "namespace", "new", "noexcept", "NULL", "nullptr", "operator", "override", "private", "protected", "public", "register", "reinterpret_cast", "requires", "restrict", "return", "short", "signed", "sizeof", "static", "static_assert", "static_cast", "struct", "switch", "template", "this", "thread_local", "throw", "true", "try", "typedef", "typeid", "typename", "union", "unsigned", "using", "virtual", "void", "volatile", "wchar_t", "while"],
        directives: true, ..BASE
    },
    Lang {
        names: &["c#", "cs", "csharp", "csx"],
        keywords: &["abstract", "as", "async", "await", "base", "bool", "break", "byte", "case", "catch", "char", "checked", "class", "const", "continue", "decimal", "default", "delegate", "do", "double", "else", "enum", "event", "explicit", "extern", "false", "finally", "fixed", "float", "for", "foreach", "get", "goto", "if", "implicit", "in", "init", "int", "interface", "internal", "is", "lock", "long", "nameof", "namespace", "new", "null", "object", "operator", "out", "override", "params", "partial", "private", "protected", "public", "readonly", "record", "ref", "required", "return", "sbyte", "sealed", "set", "short", "sizeof", "stackalloc", "static", "string", "struct", "switch", "this", "throw", "true", "try", "typeof", "uint", "ulong", "unchecked", "unsafe", "ushort", "using", "var", "virtual", "void", "volatile", "when", "where", "while", "with", "yield"],
        strings: &[("\"\"\"", "\"\"\"", 0, true), ("$@\"", "\"", 0, true), ("@$\"", "\"", 0, true), ("@\"", "\"", 0, true), ("\"", "\"", b'\\', false), ("'", "'", b'\\', false)],
        directives: true, at_names: true, ..BASE
    },
    Lang {
        names: &["glsl", "vert", "frag", "geom", "comp", "vs", "fs", "hlsl", "fx", "hlsli", "cg", "shader", "gdshader", "gdshaderinc", "wgsl"],
        keywords: &["attribute", "bool", "break", "buffer", "bvec2", "bvec3", "bvec4", "case", "cbuffer", "const", "continue", "default", "discard", "do", "double", "else", "false", "flat", "float", "float2", "float2x2", "float3", "float3x3", "float4", "float4x4", "for", "global", "group_uniforms", "groupshared", "half", "half2", "half3", "half4", "highp", "if", "in", "inout", "instance", "int", "int2", "int3", "int4", "invariant", "isampler2D", "ivec2", "ivec3", "ivec4", "layout", "lowp", "mat2", "mat3", "mat4", "matrix", "mediump", "out", "packoffset", "precision", "register", "render_mode", "return", "RWStructuredBuffer", "RWTexture2D", "sampler", "sampler2D", "sampler2DArray", "sampler3D", "samplerCube", "SamplerState", "shader_type", "shared", "smooth", "static", "struct", "StructuredBuffer", "switch", "Texture2D", "Texture3D", "TextureCube", "true", "uint", "uint2", "uint3", "uint4", "uniform", "usampler2D", "uvec2", "uvec3", "uvec4", "varying", "vec2", "vec3", "vec4", "void", "while"],
        directives: true, ..BASE
    },
    Lang {
        names: &["sh", "bash", "shell", "zsh", "ksh", "fish", "console", "shellscript"],
        keywords: &["alias", "break", "case", "cd", "continue", "do", "done", "echo", "elif", "else", "esac", "eval", "exec", "exit", "export", "fi", "for", "function", "if", "in", "local", "read", "readonly", "return", "select", "set", "shift", "source", "sudo", "then", "trap", "unset", "until", "while"],
        line: &["#"], block: &[],
        strings: &[("\"", "\"", b'\\', true), ("'", "'", 0, true)],
        ident: "-", spaced_comment: true, types: false, dollar: true, ..BASE
    },
    Lang {
        names: &["powershell", "ps1", "psm1", "psd1", "pwsh", "ps"],
        keywords: &["begin", "break", "catch", "class", "continue", "do", "dynamicparam", "else", "elseif", "end", "enum", "exit", "filter", "finally", "for", "foreach", "function", "if", "in", "param", "process", "return", "switch", "throw", "trap", "try", "until", "using", "while"],
        line: &["#"], block: &[("<#", "#>")],
        strings: &[("@\"", "\"@", 0, true), ("@'", "'@", 0, true), ("\"", "\"", b'`', true), ("'", "'", 0, true)],
        ignore_case: true, ident: "-", spaced_comment: true, dollar: true, ..BASE
    },
    Lang {
        names: &["sql", "sqlite", "mysql", "postgresql", "postgres", "psql", "plsql", "tsql"],
        keywords: &["add", "all", "alter", "and", "as", "asc", "begin", "between", "bigint", "blob", "boolean", "by", "cascade", "case", "char", "check", "column", "commit", "constraint", "create", "cross", "database", "date", "decimal", "default", "delete", "desc", "distinct", "drop", "else", "end", "except", "exists", "explain", "false", "float", "foreign", "from", "full", "function", "grant", "group", "having", "if", "in", "index", "inner", "insert", "int", "integer", "intersect", "into", "is", "join", "key", "left", "like", "limit", "not", "null", "numeric", "offset", "on", "or", "order", "outer", "over", "partition", "pragma", "primary", "procedure", "real", "recursive", "references", "replace", "returning", "revoke", "right", "rollback", "select", "set", "table", "text", "then", "timestamp", "to", "transaction", "trigger", "true", "truncate", "union", "unique", "update", "using", "vacuum", "values", "varchar", "view", "virtual", "when", "where", "with"],
        line: &["--"],
        strings: &[("'", "'", 0, true), ("\"", "\"", 0, false)],
        ignore_case: true, types: false, ..BASE
    },
    Lang {
        names: &["yaml", "yml"],
        keywords: &["true", "false", "null", "yes", "no", "on", "off"],
        line: &["#"], block: &[],
        strings: &[("\"", "\"", b'\\', true), ("'", "'", 0, true)],
        spaced_comment: true, ident: "-", types: false, key: b':', string_keys: true, ..BASE
    },
    Lang {
        names: &["toml", "ini", "cfg", "conf", "properties", "editorconfig", "env", "tscn", "tres", "import"],
        keywords: &["true", "false", "yes", "no", "on", "off", "null"],
        line: &["#", ";"], block: &[],
        strings: &[("\"\"\"", "\"\"\"", b'\\', true), ("'''", "'''", 0, true), ("\"", "\"", b'\\', false), ("'", "'", 0, false)],
        spaced_comment: true, ident: "-", types: false, key: b'=', ..BASE
    },
    Lang {
        names: &["lua", "luau"],
        keywords: &["and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil", "not", "or", "repeat", "return", "self", "then", "true", "until", "while"],
        line: &["--"], block: &[("--[[", "]]"), ("--[=[", "]=]"), ("--[==[", "]==]")],
        strings: &[("[[", "]]", 0, true), ("[=[", "]=]", 0, true), ("[==[", "]==]", 0, true), ("\"", "\"", b'\\', false), ("'", "'", b'\\', false)],
        ..BASE
    },
];

fn find_lang(lang: &str) -> Option<&'static Lang> {
    let name = lang.trim().rsplit(['.', '/', '\\']).next()?.to_lowercase();
    LANGS.iter().find(|l| l.names.contains(&name.as_str()))
}

/// Da `from`, la fine dopo `close`; se non si chiude, la fine del testo (o della riga).
fn string_end(b: &[u8], from: usize, close: &[u8], escape: u8, multi: bool) -> usize {
    let mut i = from;
    while i < b.len() {
        if b[i] == b'\n' && !multi {
            return i;
        }
        if escape != 0 && b[i] == escape {
            // Un a capo protetto non chiude; ma il prossimo giro lo deve vedere se la stringa sta su una riga.
            i += if !multi && b.get(i + 1) == Some(&b'\n') { 1 } else { 2 };
        } else if b[i..].starts_with(close) {
            return i + close.len();
        } else {
            i += 1;
        }
    }
    b.len()
}

/// Espressione regolare JavaScript che comincia in `at`, se si chiude sulla stessa riga.
fn regex_end(b: &[u8], at: usize) -> Option<usize> {
    let mut class = false;
    let mut i = at + 1;
    // Oltre 1000 caratteri non si colora: senza tetto, una riga di `/` mai chiuse costa il quadrato.
    while i < b.len().min(at + 1000) {
        match b[i] {
            b'\n' => return None,
            b'\\' => i += 1,
            b'[' => class = true,
            b']' => class = false,
            b'/' if !class => {
                i += 1;
                while b.get(i).is_some_and(u8::is_ascii_alphabetic) {
                    i += 1;
                }
                return Some(i);
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Stringhe grezze di Rust (`r#"…"#`) e C++ (`R"x(…)x"`): `i` è dopo il prefisso.
fn raw_string_end(b: &[u8], i: usize, rust: bool) -> Option<usize> {
    if rust {
        let hashes = b[i..].iter().take_while(|c| **c == b'#').count();
        if b.get(i + hashes) != Some(&b'"') {
            return None;
        }
        // Il confronto costa quanto i cancelletti: oltre 255 Rust non li ammette.
        let close = [&b"\""[..], &b"#".repeat(hashes.min(255))].concat();
        return Some(string_end(b, i + hashes + 1, &close, 0, true));
    }
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let n = b[i + 1..].iter().take(17).position(|c| *c == b'(')?;
    let close = [&b")"[..], &b[i + 1..i + 1 + n], b"\""].concat();
    Some(string_end(b, i + 2 + n, &close, 0, true))
}

fn lex(t: &str, l: &Lang, c: &Colors, out: &mut Lines) {
    let b = t.as_bytes();
    let is_ident = |x: u8| x.is_ascii_alphanumeric() || x == b'_' || x >= 0x80 || l.ident.as_bytes().contains(&x);
    let ident_end = |mut i: usize| {
        while i < b.len() && is_ident(b[i]) {
            i += 1;
        }
        i
    };
    let plain_end = |mut i: usize| {
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 0x80) {
            i += 1;
        }
        i
    };
    // `done`: fin dove è già scritto. `last`: ultimo carattere non vuoto. `depth`: graffe aperte (CSS).
    let (mut i, mut done, mut last, mut depth) = (0, 0, b'\n', 0usize);
    while i < b.len() {
        let x = b[i];
        if x.is_ascii_whitespace() {
            if x == b'\n' {
                last = x;
            }
            i += 1;
            continue;
        }
        let line_start = last == b'\n' || (l.key == b':' && last == b'-' && b[..i].ends_with(b"- "));
        let spaced = i == 0 || b[i - 1].is_ascii_whitespace();
        let rest = &b[i..];
        let mut token: Option<(usize, u32)> = None;

        if let Some((open, close)) = l.block.iter().find(|(o, _)| rest.starts_with(o.as_bytes())) {
            token = Some((string_end(b, i + open.len(), close.as_bytes(), 0, true), c.comment));
        } else if (!l.spaced_comment || spaced) && l.line.iter().any(|m| rest.starts_with(m.as_bytes())) {
            token = Some((rest.iter().position(|x| *x == b'\n').map_or(b.len(), |n| i + n), c.comment));
        } else if l.key != 0 && line_start && x != b'"' && x != b'\'' && !rest.starts_with(b"- ") {
            token = key_end(b, i, l.key).map(|(end, section)| (end, if section { c.keyword } else { c.name }));
        }
        // Nei file di configurazione un apostrofo dentro una parola non apre una stringa.
        let glued = l.key != 0 && i > 0 && is_ident(b[i - 1]);
        if token.is_none()
            && !glued
            && let Some((open, close, escape, multi)) = l.strings.iter().find(|s| rest.starts_with(s.0.as_bytes()))
        {
            let end = string_end(b, i + open.len(), close.as_bytes(), *escape, *multi);
            let key = l.string_keys && b[end..].iter().find(|x| **x != b' ') == Some(&b':');
            token = Some((end, if key { c.name } else { c.string }));
        }
        if token.is_none() {
            let next = b.get(i + 1).copied().unwrap_or(b' ');
            let word = next.is_ascii_alphabetic() || next == b'_' || next >= 0x80;
            token = match x {
                b'\'' if l.rust => match t[i + 1..].chars().next() {
                    Some('\\') => Some((string_end(b, i + 1, b"'", b'\\', false), c.string)),
                    Some(ch) if b.get(i + 1 + ch.len_utf8()) == Some(&b'\'') => Some((i + 2 + ch.len_utf8(), c.string)),
                    _ => Some((plain_end(i + 1), c.name)),
                },
                b'/' if l.regex && b"\n(,=:[!&|?{};".contains(&last) => regex_end(b, i).map(|e| (e, c.string)),
                b'#' if l.css => {
                    let end = ident_end(i + 1);
                    let hex = matches!(end - i - 1, 3 | 4 | 6 | 8) && b[i + 1..end].iter().all(u8::is_ascii_hexdigit);
                    Some((end, if hex && depth > 0 { c.number } else { c.name }))
                }
                b'#' if l.directives && word => Some((plain_end(i + 1), c.keyword)),
                b'@' if l.at_names && word => Some((ident_end(i + 1), if l.css { c.keyword } else { c.name })),
                b'$' if l.dollar && word => Some((plain_end(i + 1), c.name)),
                b'.' if l.css && depth == 0 && word => Some((ident_end(i + 1), c.name)),
                b'0'..=b'9' => {
                    let hex = next == b'x' || next == b'X';
                    let mut e = i + 1;
                    while e < b.len() {
                        let after_digit = b.get(e + 1).is_some_and(u8::is_ascii_digit);
                        let ok = b[e].is_ascii_alphanumeric()
                            || b[e] == b'_'
                            || (b[e] == b'.' && after_digit)
                            || (b[e] == b'\'' && l.directives && after_digit)
                            || (matches!(b[e], b'+' | b'-') && matches!(b[e - 1], b'e' | b'E') && !hex && after_digit)
                            || (b[e] == b'%' && l.css);
                        if !ok {
                            break;
                        }
                        e += 1;
                    }
                    Some((e, c.number))
                }
                _ if is_ident(x) => {
                    let end = ident_end(i);
                    let word = &t[i..end];
                    let raw = match word {
                        "r" | "br" | "cr" if l.rust => raw_string_end(b, end, true),
                        "R" | "LR" | "uR" | "UR" | "u8R" if l.directives => raw_string_end(b, end, false),
                        _ => None,
                    };
                    let after = b.get(end).copied().unwrap_or(b' ');
                    let keyword = || l.keywords.iter().any(|k| if l.ignore_case { k.eq_ignore_ascii_case(word) } else { *k == word });
                    if let Some(end) = raw {
                        Some((end, c.string))
                    } else if l.css && depth > 0 && after == b':' {
                        Some((end, c.name))
                    } else if last != b'.' && keyword() {
                        Some((end, c.keyword))
                    } else if after == b'(' || (l.rust && after == b'!' && b.get(end + 1) != Some(&b'=')) || (l.types && x.is_ascii_uppercase()) {
                        Some((end, c.name))
                    } else {
                        // Parola qualunque: resta nel testo semplice.
                        last = b[end - 1];
                        i = end;
                        continue;
                    }
                }
                _ => None,
            };
        }
        match token {
            Some((end, color)) => {
                out.emit(&t[done..i], None);
                out.emit(&t[i..end], Some(color));
                last = b[end - 1];
                i = end;
                done = end;
            }
            None => {
                match x {
                    b'{' => depth += 1,
                    b'}' => depth = depth.saturating_sub(1),
                    _ => {}
                }
                last = x;
                i += 1;
            }
        }
    }
    out.emit(&t[done..], None);
}

/// Chiave di configurazione che comincia a inizio riga in `i`: fine, ed è una `[sezione]`?
fn key_end(b: &[u8], i: usize, sign: u8) -> Option<(usize, bool)> {
    let end = b[i..].iter().position(|x| *x == b'\n').map_or(b.len(), |n| i + n);
    let line = b[i..end].trim_ascii_end();
    if sign == b'=' && line[0] == b'[' {
        // Non una riga di un elenco su più righe, come `["a", "b"],`.
        let name = line.iter().find(|x| **x != b'[')?;
        return (line.ends_with(b"]") && (name.is_ascii_alphabetic() || *name == b'_') && !line.contains(&b',')).then_some((i + line.len(), true));
    }
    let n = line.iter().enumerate().position(|(n, x)| *x == sign && (sign == b'=' || line.get(n + 1).is_none_or(|x| *x == b' ')))?;
    let key = line[..n].trim_ascii_end();
    (!key.is_empty() && !key.iter().any(|x| b"{}[],\"'".contains(x))).then_some((i + key.len(), false))
}

/// HTML e XML; dentro `<script>` e `<style>` valgono i loro linguaggi.
fn markup(t: &str, c: &Colors, out: &mut Lines) {
    let b = t.as_bytes();
    let (mut i, mut done) = (0, 0);
    while let Some(n) = b[i..].iter().position(|x| *x == b'<') {
        i += n;
        let rest = &b[i..];
        if rest.starts_with(b"<!--") || rest.starts_with(b"<![CDATA[") {
            let comment = rest[2] == b'-';
            let end = string_end(b, i + 4, if comment { b"-->" } else { b"]]>" }, 0, true);
            out.emit(&t[done..i], None);
            out.emit(&t[i..end], Some(if comment { c.comment } else { c.string }));
            (i, done) = (end, end);
            continue;
        }
        let slash = rest.get(1).is_some_and(|x| b"/!?".contains(x)) as usize;
        if !rest.get(1 + slash).is_some_and(|x| x.is_ascii_alphabetic() || *x == b'_') {
            i += 1;
            continue;
        }
        let is_name = |x: u8| x.is_ascii_alphanumeric() || b"_-:.@".contains(&x) || x >= 0x80;
        let name_end = |mut i: usize| {
            while i < b.len() && is_name(b[i]) {
                i += 1;
            }
            i
        };
        let from = i + 1 + slash;
        let end = name_end(from);
        let tag = &t[from..end];
        out.emit(&t[done..from], None);
        out.emit(tag, Some(c.keyword));
        (i, done) = (end, end);
        // Attributi, fino a `>`.
        while i < b.len() && b[i] != b'>' && b[i] != b'<' {
            let (end, color) = match b[i] {
                q @ (b'"' | b'\'') => (string_end(b, i + 1, &[q], 0, true), c.string),
                x if is_name(x) => (name_end(i), c.name),
                _ => {
                    i += 1;
                    continue;
                }
            };
            out.emit(&t[done..i], None);
            out.emit(&t[i..end], Some(color));
            (i, done) = (end, end);
        }
        let inner = if tag.eq_ignore_ascii_case("script") { JS } else if tag.eq_ignore_ascii_case("style") { CSS } else { continue };
        if slash == 0 && b.get(i) == Some(&b'>') && b[i - 1] != b'/' {
            i += 1;
            out.emit(&t[done..i], None);
            let close = tag.len() + 2;
            let end = (i..b.len()).find(|p| b[*p] == b'<' && b.get(p + 1) == Some(&b'/') && b.get(p + 2..p + close).is_some_and(|w| w.eq_ignore_ascii_case(tag.as_bytes()))).unwrap_or(b.len());
            lex(&t[i..end], &LANGS[inner], c, out);
            (i, done) = (end, end);
        }
    }
    out.emit(&t[done..], None);
}

// ---------------------------------------------------------------- prove

#[cfg(test)]
mod tests {
    use super::*;
    use i_slint_core::styled_text::{StyledText, get_raw_text};

    const C: Colors = Colors { keyword: 0x100001, string: 0x200002, comment: 0x300003, number: 0x400004, name: 0x500005 };

    /// Il testo che si vedrebbe; fallisce se Slint rifiuta.
    fn shown(s: &str) -> String {
        match StyledText::from_markdown(s) {
            Ok(t) => get_raw_text(&t).into_owned(),
            Err(e) => panic!("rifiutato: {e}\n{}", s.chars().take(600).collect::<String>()),
        }
    }

    fn check(md: &str) -> Vec<Block> {
        let all = blocks(md, &C);
        let lines = md.split('\n').count();
        for b in &all {
            assert!(b.line >= 1 && b.line <= lines, "riga {} di {lines}", b.line);
            shown(&b.text);
            for cell in &b.cells {
                shown(cell);
            }
            if b.kind == Kind::Code {
                check_code(&b.source, &b.cells);
                assert!(b.text.is_empty());
            } else if !b.text.contains(['\n', NBSP])
                && !b.text.is_empty()
                // Rileggere toglie il segno d'inizio file, e crea i link che nell'HTML mostrato non ci sono.
                && !b.text.starts_with('\u{feff}')
                && (!b.text.contains("://") || b.text.contains("](<"))
            {
                // Rileggendo il risultato deve tornare identico: gli stili non si perdono né si spostano.
                let again = blocks(&b.text, &C);
                assert_eq!(again.len(), 1, "{:?}", b.text);
                assert_eq!(again[0].text, b.text);
            }
        }
        all
    }

    /// Le righe colorate mostrano esattamente il codice di partenza.
    fn check_code(source: &str, lines: &[String]) {
        assert_eq!(lines.len(), source.split('\n').count());
        let source = source.replace("\r\n", "\n");
        for (line, src) in lines.iter().zip(source.split('\n')) {
            let clean = |s: &str| -> String { s.replace('\t', "    ").replace('\u{e541}', "\u{fffd}").chars().map(|c| if c.is_whitespace() || c.is_control() { ' ' } else { c }).collect::<String>().trim_end().into() };
            assert!(!line.contains('\n'));
            assert!(!line.is_empty());
            assert_eq!(clean(&shown(line)), clean(src));
        }
    }

    fn colored(src: &str, lang: &str) -> String {
        let lines = code(src, lang, &C);
        check_code(src, &lines);
        let mut s = lines.join("\n");
        for (n, k) in [("100001", "K"), ("200002", "S"), ("300003", "C"), ("400004", "N"), ("500005", "F")] {
            s = s.replace(&format!("<font color=\"#{n}\">"), &format!("{k}‹"));
        }
        s.replace("</font>", "›").replace(NBSP, "·").replace('\\', "").replace("&#96;", "`")
    }

    fn kinds(md: &str) -> Vec<(Kind, u8, String, u8, String, usize)> {
        check(md).into_iter().map(|b| (b.kind, b.level, b.marker, b.quote, b.text, b.line)).collect()
    }

    #[test]
    fn structure() {
        use Kind::*;
        let t = |k, l, m: &str, q, t: &str, n| (k, l, m.to_string(), q, t.to_string(), n);
        assert_eq!(kinds("# Uno\n\ndue\ntre  \nquattro\n\n***\nSotto\n---\n"), [t(Heading, 1, "", 0, "Uno", 1), t(Text, 0, "", 0, "due tre\nquattro", 3), t(Rule, 0, "", 0, "", 7), t(Heading, 2, "", 0, "Sotto", 8)]);
        assert_eq!(
            kinds("- a\n  - b\n\n    altro\n3. c\n4. d\n- [ ] e\n- [x] f\n-\n"),
            [t(Item, 0, "•", 0, "a", 1), t(Item, 1, "•", 0, "b", 2), t(Item, 1, "", 0, "altro", 4), t(Item, 0, "3.", 0, "c", 5), t(Item, 0, "4.", 0, "d", 6), t(Item, 0, "☐", 0, "e", 7), t(Item, 0, "☑", 0, "f", 8), t(Item, 0, "•", 0, "", 9)]
        );
        assert_eq!(kinds("> a\n>\n> > b\n\nc"), [t(Text, 0, "", 1, "a", 1), t(Text, 0, "", 2, "b", 3), t(Text, 0, "", 0, "c", 5)]);
        assert_eq!(kinds("- # T"), [t(Item, 0, "•", 0, "", 1), t(Heading, 1, "", 0, "T", 1)]);
        assert_eq!(kinds("- - x"), [t(Item, 0, "•", 0, "", 1), t(Item, 1, "•", 0, "x", 1)]);
    }

    #[test]
    fn tables_images_code() {
        let all = check("| a | **b** |\n|---|:-:|\n| 1 \\| 2 | ![i](x.png) |\n| solo |\n\nprima ![una *foto*](img/a b.png) ![due](<img/a b.png>) dopo\n\n> ```rust,ignore\n> let x = 1;\n>\n> y\n> ```\n\n    rientrato\n      ancora\n");
        assert_eq!(all[0].cells, ["a", "**b**"]);
        assert_eq!((all[0].level, all[1].level), (1, 0));
        assert_eq!(all[1].cells, ["1 | 2", "[i](<x.png>)"]);
        assert_eq!(all[2].cells, ["solo", ""]);
        assert_eq!(all[2].line, 4);
        let img = all.iter().find(|b| b.kind == Kind::Image).unwrap();
        assert_eq!((img.text.as_str(), img.source.as_str()), ("due", "img/a b.png"));
        let codes: Vec<_> = all.iter().filter(|b| b.kind == Kind::Code).collect();
        assert_eq!((codes[0].lang.as_str(), codes[0].source.as_str(), codes[0].line, codes[0].quote), ("rust", "let x = 1;\n\ny", 9, 1));
        assert_eq!(codes[0].cells[1], "\u{a0}");
        assert_eq!((codes[1].source.as_str(), codes[1].line), ("rientrato\n  ancora", 14));
        // Recinto mai chiuso, e recinto vuoto.
        let open = check("```py\nx = 1");
        assert_eq!((open[0].source.as_str(), open[0].line), ("x = 1", 2));
        assert_eq!(check("```\n```")[0].cells, ["\u{a0}"]);
        // Intestazione YAML.
        let head = check("---\nname: x\n---\n# T\n");
        assert_eq!((head[0].kind, head[0].line, head[1].kind, head[1].line), (Kind::Code, 2, Kind::Heading, 4));
    }

    #[test]
    fn inline() {
        let one = |md: &str| {
            let all = check(md);
            assert_eq!(all.len(), 1, "{all:?}");
            all[0].text.clone()
        };
        assert_eq!(one("a **b** *c* ~~d~~ `e` [f](g)"), "a **b** _c_ ~~d~~ `e` [f](<g>)");
        assert_eq!(one("**x `y` z** ***w***"), "**x `y` z _w_**");
        assert_eq!(one("[**a** b](u)"), "**[a](<u>)** [b](<u>)");
        // Una lettera attaccata a uno stile che comincia con un segno: serve l'entità.
        assert_eq!(one("x[**a**](u)y"), "&#120;**[a](<u>)**&#121;");
        assert_eq!(shown("&#120;**[a](<u>)**&#121;"), "xay");
        assert_eq!(shown(&one("a <b>x</b> &lt;u&gt; <font color=\"red\">")), "a <b>x</b> <u> <font color=\"red\">");
        assert_eq!(shown(&one("\\# 1\\. \\- `` a`b `` \u{e541}")), "# 1. - a`b \u{fffd}");
        assert_eq!(shown(&one("1986\\. Un anno")), "1986. Un anno");
        assert_eq!(one("vedi https://a.it/x_(y)). Fine"), "vedi [https://a.it/x\\_(y)](<https://a.it/x_(y)>)). Fine");
        assert_eq!(one("<me@x.it>"), "[me@x.it](<mailto:me@x.it>)");
        assert_eq!(shown(&one("<div>\n  <b>ciao</b>\n</div>")), "<div>\n\u{a0}\u{a0}<b>ciao</b>\n</div>");
    }

    #[test]
    fn code_colors() {
        assert_eq!(colored("fn a<'x>(s: &'x str) { // c\n\tr#\"a\"b\"#; 'z' }", "rs"), "K‹fn› a<F‹'x›>(s: &F‹'x› K‹str›) { C‹// c›\n····S‹r#\"a\"b\"#›; S‹'z'› }");
        assert_eq!(colored("/* a\n\n  b */ x", "c++"), "C‹/* a›\n·\n··C‹b */› x");
        assert_eq!(colored("@a\ndef f(x):\n  '''q\n  w''' # e", "main.py"), "F‹@a›\nK‹def› F‹f›(x):\n··S‹'''q›\n··S‹w'''› C‹# e›");
        assert_eq!(colored("{\"a\": [1, -2.5e-3, \"b\", null]}", "json"), "{F‹\"a\"›: [N‹1›, -N‹2.5e-3›, S‹\"b\"›, K‹null›]}");
        assert_eq!(colored("<a href=\"x\">t</a><script>let y</script>", "html"), "<K‹a› F‹href›=S‹\"x\"›>t</K‹a›><K‹script›>K‹let› y</K‹script›>");
        assert_eq!(colored("a { color: #fff; width: 10px }", "css"), "a { F‹color›: N‹#fff›; F‹width›: N‹10px› }");
        assert_eq!(colored("var x = $A/B # n", "gdscript"), "K‹var› x = F‹$A›/F‹B› C‹# n›");
        assert_eq!(colored("#define X\nvec3 c = vec3(1.0);", "gdshader"), "K‹#define› F‹X›\nK‹vec3› c = K‹vec3›(N‹1.0›);");
        assert_eq!(colored("echo \"$x\" a#b # c", "bash"), "K‹echo› S‹\"$x\"› a#b C‹# c›");
        assert_eq!(colored("Get-Item $x -Path 'a' <# b #>", "powershell"), "F‹Get-Item› F‹$x› -Path S‹'a'› C‹<# b #>›");
        assert_eq!(colored("SELECT a FROM t WHERE b='it''s' -- c", "sql"), "K‹SELECT› a K‹FROM› t K‹WHERE› b=S‹'it'›S‹'s'› C‹-- c›");
        assert_eq!(colored("a: it's\n- b: 1 # c", "yaml"), "F‹a›: it's\n- F‹b›: N‹1› C‹# c›");
        assert_eq!(colored("[pack.a]\nk = \"v\"\nz = [\n[\"a\"],\n]", "toml"), "K‹[pack.a]›\nF‹k› = S‹\"v\"›\nF‹z› = [\n[S‹\"a\"›],\n]");
        assert_eq!(colored("local s = [[a\nb]] --[[c]]", "lua"), "K‹local› s = S‹[[a›\nS‹b]]› C‹--[[c]]›");
        assert_eq!(colored("x = /[\"/]+/g; y = a / b", "ts"), "x = S‹/[\"/]+/g›; y = a / b");
        assert_eq!(colored("- 1. # *x*\r\n\r\n", "boh"), "- 1. # *x*\n·\n·");
    }

    /// Pezzi messi a caso (sempre gli stessi): niente panic, niente rifiuti, testo del codice intatto.
    #[test]
    fn random_input() {
        const BITS: &[&str] = &["*", "**", "_", "~~", "`", "``", "```", "\n", "\n\n", " ", "  \n", "\t", "    ", "a", "b1", "è", "😀", "👨‍👩‍👧", "“", "[", "]", "(u)", "](", "![", "<", ">", "</", "<u>", "</font>", "<font color=", "<!--", "-->", "&", "&amp;", "&#10;", "&#32;", "#", "# ", "- ", "+ ", "1. ", "1)", "> ", "|", "|---|---|\n", "| a | b |\n", "---\n", "===", "\\", "\"", "'", "\"\"\"", "/*", "*/", "//", "--", "--[[", "]]", "{", "}", ":", "=", "0x1", "3.5", "$", "@", "r#", "R\"", "\r\n", "\r", "\0", "\u{e541}", "\u{2028}", "\u{a0}", "\u{200b}", "\u{b}", "http://a.b", "https://", "<script>", "</script>", "[x] ", "[a]: b\n", ".", "!", "\u{feff}", "fn", "let "];
        let langs: Vec<&str> = LANGS.iter().map(|l| l.names[0]).chain(["", "boh"]).collect();
        let mut seed = 0x9e3779b97f4a7c15u64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % n
        };
        let mut bad = vec![];
        for round in 0..60_000 {
            let s: String = (0..1 + next(24)).map(|_| BITS[next(BITS.len())]).collect();
            let run = std::panic::catch_unwind(|| {
                check(&s);
                let lang = langs[round % langs.len()];
                check_code(&s, &code(&s, lang, &C));
            });
            if run.is_err() {
                bad.push(format!("giro {round}: {s:?}"));
                assert!(bad.len() < 5, "{bad:#?}");
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// Ingressi fatti per mettere in crisi: devono finire in fretta e restare accettati.
    #[test]
    fn hostile_input() {
        let n = 50_000;
        for (name, s) in [
            ("citazioni", ">".repeat(n)),
            ("elenchi", "- ".repeat(n) + "a"),
            ("elenchi a gradini", (0..700).map(|i| format!("{}- a\n", "  ".repeat(i))).collect()),
            ("quadre", "[".repeat(n)),
            ("immagini", "![".repeat(n)),
            ("immagini annidate", "![a".repeat(3000) + &"](b)".repeat(3000)),
            ("asterischi", "*a **b ".repeat(n / 7)),
            ("grassetti", "**a**b".repeat(n / 6)),
            ("apici", "`a``b".repeat(n / 5)),
            ("html", "<a ".repeat(n / 3)),
            ("tabella", "|a".repeat(500) + "\n" + &"|-".repeat(500) + "\n" + &"|\n".repeat(200)),
            ("indirizzi", "http://a.b)))) ".repeat(n / 15)),
            ("parentesi", "http://a".to_string() + &")".repeat(n)),
            ("recinto", "```rust\n".to_string() + &"\"/*'".repeat(n / 4)),
        ] {
            let t = std::time::Instant::now();
            let all = blocks(&s, &C);
            let ms = t.elapsed().as_millis();
            println!("{name}: {} blocchi, {ms} ms", all.len());
            assert!(ms < 3000, "{name}: {ms} ms");
            for b in &all {
                shown(&b.text);
                b.cells.iter().for_each(|c| drop(shown(c)));
            }
        }
        for l in LANGS {
            for s in ["\"", "'", "/*", "<!--", "<script>", "[", "a:", "a ", "r#", "$a", "<a b=", "\\", "{\"a\":1},", "/["] {
                let s = s.repeat(n / s.len());
                let t = std::time::Instant::now();
                let lines = code(&s, l.names[0], &C);
                assert!(t.elapsed().as_millis() < 1000, "{} {:?}: {:?}", l.names[0], &s[..8], t.elapsed());
                // Slint va in panic sopra 65535 stili su una riga.
                assert!(lines[0].matches("<font").count() <= MAX_STYLES);
                check_code(&s, &lines);
            }
        }
    }

    /// Misura, da lanciare a mano: `cargo test --profile fast -p planner --lib markdown -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn speed() {
        let page = "# Titolo\n\nUn paragrafo con **grassetto**, *corsivo*, `codice` e [link](https://a.it/b_c).\nSeconda riga, con altre parole normali per fare volume.\n\n- voce\n  - [ ] dentro\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rust\nfn main() {\n    let x = \"ciao\"; // nota\n    println!(\"{x} {}\", 1 + 2);\n}\n```\n\n";
        let md = page.repeat((1 << 20) / page.len() + 1);
        let prose = "Parole normali di un documento lungo, con *qualche* segno. ".repeat(20) + "\n\n";
        let prose = prose.repeat((1 << 20) / prose.len() + 1);
        for (name, s) in [("misto", &md), ("prosa", &prose)] {
            for _ in 0..3 {
                let t = std::time::Instant::now();
                let all = blocks(s, &C);
                let read = t.elapsed();
                let t = std::time::Instant::now();
                all.iter().for_each(|b| {
                    shown(&b.text);
                    b.cells.iter().for_each(|c| drop(shown(c)));
                });
                println!("{name}: {} byte, {} blocchi, lettura {read:?}, Slint {:?}", s.len(), all.len(), t.elapsed());
            }
        }
        let src = include_str!("lib.rs");
        let src = src.repeat((1 << 20) / src.len() + 1);
        for l in ["rs", "js", "sql", "yaml", "html"] {
            let t = std::time::Instant::now();
            let n = code(&src, l, &C).len();
            println!("codice {l}: {} byte, {n} righe, {:?}", src.len(), t.elapsed());
        }
    }
}
