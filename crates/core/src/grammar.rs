//! Grammatica di `apply`: un'operazione per riga.
use crate::{KIND, PRIO, STATUS, tr, tr_later, translate};
use rusqlite::types::Value;

type Res<T> = Result<T, String>;

/// Riferimento a un nodo: `n7`, `$nome` oppure `root`.
#[derive(Debug, Clone, PartialEq)]
pub enum Ref {
    Root,
    Id(i64),
    Name(String),
}

#[derive(Debug)]
pub enum Op {
    Add { parent: Ref, title: String, name: Option<String>, fields: Vec<(&'static str, Value)> },
    Set { id: Ref, fields: Vec<(&'static str, Value)> },
    Mv { id: Ref, parent: Ref, pos: Option<usize> },
    Dep { id: Ref, edits: Vec<(bool, Ref)> },
    Del { id: Ref },
}

/// Controllo unico di ogni testo che entra, da finestra e agenti. Toglie ciò che non si vede
/// ma può ingannare: caratteri di controllo, inversioni di direzione che fanno leggere una cosa
/// per un'altra, spazi invisibili e caratteri "tag", usati per nascondere istruzioni a un'AI.
/// Restano gli unificatori 200C e 200D, che servono alle emoji composte e ad alcune lingue.
pub fn clean(s: &str) -> String {
    let hidden = |c: char| match c {
        '\n' | '\t' | '\r' => false,
        '\u{AD}' | '\u{61C}' | '\u{180E}' | '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}'
        | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}' | '\u{E0000}'..='\u{E0FFF}' => true,
        c => c.is_control(),
    };
    s.chars().filter(|c| !hidden(*c)).collect()
}

/// Come `clean`, per le caselle di una riga: a capo e tabulazioni diventano spazi.
pub fn clean_line(s: &str) -> String {
    clean(s).split(['\n', '\t', '\r']).map(str::trim).filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" ")
}

struct Tok {
    key: Option<String>,
    val: String,
    quoted: bool,
}

/// Scrive una stringa con le virgolette della grammatica.
pub fn quote(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => {}
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn tokens(line: &str) -> Res<Vec<Tok>> {
    let mut out = vec![];
    let mut it = line.chars().peekable();
    loop {
        while it.next_if(|c| c.is_whitespace()).is_some() {}
        if it.peek().is_none() {
            return Ok(out);
        }
        let mut t = Tok { key: None, val: String::new(), quoted: false };
        while let Some(c) = it.next_if(|c| !c.is_whitespace()) {
            match c {
                '=' if t.key.is_none() => t.key = Some(std::mem::take(&mut t.val)),
                '"' if t.val.is_empty() => {
                    t.quoted = true;
                    loop {
                        match it.next() {
                            None => return Err(tr!("virgolette non chiuse (a capo si scrive \\n)")),
                            Some('"') => break,
                            Some('\\') => match it.next() {
                                Some('n') => t.val.push('\n'),
                                Some('t') => t.val.push('\t'),
                                Some(c @ ('"' | '\\')) => t.val.push(c),
                                Some(c) => {
                                    t.val.push('\\');
                                    t.val.push(c)
                                }
                                None => return Err(tr!("virgolette non chiuse")),
                            },
                            Some(c) => t.val.push(c),
                        }
                    }
                    if it.peek().is_some_and(|c| !c.is_whitespace()) {
                        return Err(tr!("serve uno spazio dopo le virgolette"));
                    }
                }
                c => t.val.push(c),
            }
        }
        out.push(t);
    }
}

fn reference(s: &str) -> Res<Ref> {
    if s == "root" {
        return Ok(Ref::Root);
    }
    if let Some(n) = s.strip_prefix('$').filter(|n| !n.is_empty()) {
        return Ok(Ref::Name(n.into()));
    }
    match s.strip_prefix('n').and_then(|n| n.parse().ok()) {
        Some(id) => Ok(Ref::Id(id)),
        None => Err(tr!("riferimento non valido: {} (usa n7, $nome o root)", s)),
    }
}

fn one_of(names: &[&str], v: &str, what: &str) -> Res<i64> {
    match names.iter().position(|n| *n == v) {
        Some(i) => Ok(i as i64),
        None => match v.parse::<usize>() {
            Ok(i) if i < names.len() => Ok(i as i64),
            _ => Err(tr!("{} non valido: {} ({})", what, v, names.join("|"))),
        },
    }
}

pub fn valid_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !b.iter().enumerate().all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit()) {
        return false;
    }
    let (y, m, d): (u32, u32, u32) = (s[..4].parse().unwrap(), s[5..7].parse().unwrap(), s[8..].parse().unwrap());
    let leap = y.is_multiple_of(4) && (!y.is_multiple_of(100) || y.is_multiple_of(400));
    let max = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + leap as u32,
        _ => return false,
    };
    y > 0 && (1..=max).contains(&d)
}

fn title(v: &str) -> Res<String> {
    let v = v.trim();
    if v.is_empty() {
        return Err(tr!("titolo vuoto"));
    }
    if v.contains(char::is_control) {
        return Err(tr!("il titolo deve stare su una riga, senza caratteri di controllo"));
    }
    if v.chars().count() > 500 {
        return Err(tr!("titolo oltre 500 caratteri"));
    }
    Ok(v.into())
}

fn short(v: &str, what: &str) -> Res<String> {
    let v = v.trim();
    if v.contains(char::is_control) || v.chars().count() > 200 {
        return Err(tr!("{}: massimo 200 caratteri su una riga", what));
    }
    Ok(v.into())
}

/// Solo percorsi su disco: un percorso di rete aprirebbe una connessione.
fn local_path(p: &str) -> bool {
    let b = p.as_bytes();
    // I caratteri che Windows vieta nei nomi non possono finire nel comando che mostra il file.
    !p.contains(|c: char| c.is_control() || "\"<>|?*".contains(c)) && b.len() > 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

fn field(k: &str, v: &str) -> Res<(&'static str, Value)> {
    Ok(match k {
        "title" => ("title", title(v)?.into()),
        "status" => ("status", one_of(&STATUS, v, "status")?.into()),
        "prio" => ("prio", one_of(&PRIO, v, "prio")?.into()),
        "due" if v.is_empty() || v == "none" => ("due", Value::Null),
        "due" if valid_date(v) => ("due", v.to_string().into()),
        "due" => return Err(tr!("data non valida: {} (AAAA-MM-GG o none)", v)),
        "note" if v.chars().count() > 50_000 => return Err(tr!("nota oltre 50000 caratteri")),
        "note" => ("note", v.to_string().into()),
        "kind" => ("kind", KIND[one_of(&KIND, v, "kind")? as usize].to_string().into()),
        "who" => ("who", short(v, "who")?.into()),
        "tags" => {
            let mut t: Vec<&str> = vec![];
            for x in v.split(',').map(str::trim).filter(|x| !x.is_empty()) {
                if !t.contains(&x) {
                    t.push(x)
                }
            }
            ("tags", short(&t.join(","), "tags")?.into())
        }
        "files" => {
            let f: Vec<&str> = v.lines().map(str::trim).filter(|x| !x.is_empty()).collect();
            if let Some(bad) = f.iter().find(|p| !local_path(p)) {
                return Err(tr!("percorso non valido: {} (serve un percorso locale con / al posto di \\, tipo C:/cartella/file)", bad));
            }
            if v.len() > 8000 {
                return Err(tr!("files oltre 8000 caratteri"));
            }
            ("files", f.join("\n").into())
        }
        _ => return Err(tr!("campo sconosciuto: {} (title status prio due note kind who tags files)", k)),
    })
}

fn fields(toks: &[Tok]) -> Res<Vec<(&'static str, Value)>> {
    toks.iter()
        .map(|t| match &t.key {
            Some(k) => field(k, &t.val),
            None if t.quoted => Err(tr!("testo fuori posto: {}", quote(&t.val))),
            None => Err(tr!("atteso campo=valore, trovato: {}", t.val)),
        })
        .collect()
}

fn op(line: &str) -> Res<Op> {
    let t = tokens(line)?;
    let word = |i: usize, what: &str| -> Res<&str> {
        match t.get(i) {
            Some(t) if t.key.is_none() && !t.quoted => Ok(t.val.as_str()),
            _ => Err(tr!("manca {}", translate(what))),
        }
    };
    let node = |i| -> Res<Ref> {
        match reference(word(i, tr_later!("l'id del nodo"))?)? {
            Ref::Root => Err(tr!("root non è un nodo modificabile")),
            r => Ok(r),
        }
    };
    match word(0, tr_later!("l'operazione"))? {
        "add" => {
            let parent = reference(word(1, tr_later!("il genitore (id o root)"))?)?;
            let ti = match t.get(2) {
                Some(t) if t.quoted && t.key.is_none() => title(&t.val)?,
                _ => return Err(tr!("manca il titolo tra virgolette")),
            };
            let (mut name, mut rest) = (None, 3);
            if t.get(3).is_some_and(|t| t.key.is_none() && !t.quoted && t.val == "as") {
                match reference(word(4, tr_later!("$nome dopo as"))?)? {
                    Ref::Name(n) => name = Some(n),
                    _ => return Err(tr!("dopo as serve $nome")),
                }
                rest = 5;
            }
            Ok(Op::Add { parent, title: ti, name, fields: fields(&t[rest..])? })
        }
        "set" => {
            let f = fields(&t[2.min(t.len())..])?;
            let id = node(1)?;
            if f.is_empty() { Err(tr!("nessun campo da modificare")) } else { Ok(Op::Set { id, fields: f }) }
        }
        "mv" => {
            let (id, mut parent, mut pos) = (node(1)?, None, None);
            for x in &t[2..] {
                match x.key.as_deref() {
                    Some("parent") => parent = Some(reference(&x.val)?),
                    Some("pos") => match x.val.parse::<usize>() {
                        Ok(n) if n > 0 => pos = Some(n),
                        _ => return Err(tr!("pos parte da 1")),
                    },
                    _ => return Err(tr!("mv accetta parent= e pos=")),
                }
            }
            Ok(Op::Mv { id, parent: parent.ok_or_else(|| tr!("manca parent="))?, pos })
        }
        "dep" => {
            let id = node(1)?;
            let mut edits = vec![];
            for i in 2..t.len() {
                let w = word(i, tr_later!("+id o -id"))?;
                let (add, r) = match (w.strip_prefix('+'), w.strip_prefix('-')) {
                    (Some(r), _) => (true, r),
                    (_, Some(r)) => (false, r),
                    _ => return Err(tr!("atteso +id o -id, trovato: {}", w)),
                };
                match reference(r)? {
                    Ref::Root => return Err(tr!("root non può essere una dipendenza")),
                    r => edits.push((add, r)),
                }
            }
            if edits.is_empty() { Err(tr!("manca +id o -id")) } else { Ok(Op::Dep { id, edits }) }
        }
        "del" if t.len() == 2 => Ok(Op::Del { id: node(1)? }),
        "del" => Err(tr!("del vuole un solo id")),
        w => Err(tr!("operazione sconosciuta: {} (add set mv dep del)", w)),
    }
}

/// Restituisce le operazioni con il numero di riga. Righe vuote e `#` sono ignorate.
pub fn parse(src: &str) -> Res<Vec<(usize, Op)>> {
    let mut out = vec![];
    for (i, l) in src.lines().enumerate() {
        let l = l.trim();
        if !l.is_empty() && !l.starts_with('#') {
            out.push((i + 1, op(l).map_err(|e| format!("err L{}: {e}", i + 1))?));
        }
    }
    if out.is_empty() { Err(tr!("err: nessuna operazione")) } else { Ok(out) }
}
