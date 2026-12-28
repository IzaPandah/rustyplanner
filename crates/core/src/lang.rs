//! Lingua dell'interfaccia. Il testo italiano è la chiave; l'inglese sta in `lang/en`, lo stesso
//! file usato da Slint. Una voce mancante resta in italiano invece di sparire.
use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

static ENGLISH: AtomicBool = AtomicBool::new(false);
static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();

pub const LANGS: [&str; 2] = ["it", "en"];

pub fn set_lang(code: &str) {
    ENGLISH.store(code == "en", Ordering::Relaxed);
}
pub fn lang() -> &'static str {
    LANGS[ENGLISH.load(Ordering::Relaxed) as usize]
}

/// Solo ciò che serve del formato .po: una riga per `msgid` e una per `msgstr`.
fn parse(po: &str) -> HashMap<String, String> {
    let text = |l: &str| serde_json::from_str::<String>(l.trim()).unwrap_or_default();
    let (mut out, mut key, mut only_slint) = (HashMap::new(), String::new(), false);
    for l in po.lines() {
        if l.starts_with("msgctxt ") {
            // Parola con due traduzioni: il contesto lo usa solo Slint.
            only_slint = true;
        } else if let Some(k) = l.strip_prefix("msgid ") {
            key = text(k);
        } else if let Some(v) = l.strip_prefix("msgstr ") {
            let v = text(v);
            if !std::mem::take(&mut only_slint) && !key.is_empty() && !v.is_empty() {
                out.insert(std::mem::take(&mut key), v);
            }
        }
    }
    out
}

pub fn translate(t: &str) -> String {
    if !ENGLISH.load(Ordering::Relaxed) {
        return t.into();
    }
    TABLE.get_or_init(|| parse(include_str!("../../../lang/en/LC_MESSAGES/planner.po"))).get(t).cloned().unwrap_or_else(|| t.into())
}

/// Riempie `{}` in ordine e `{0}` per numero. I valori non vengono riletti: possono contenere graffe.
pub fn fill(t: &str, args: &[&dyn Display]) -> String {
    let (mut out, mut rest, mut next) = (String::new(), t, 0);
    while let Some(i) = rest.find('{') {
        out += &rest[..i];
        rest = &rest[i..];
        let end = rest.find('}').unwrap_or(0);
        let which = match &rest[1..end.max(1)] {
            "" if end == 1 => {
                next += 1;
                Some(next - 1)
            }
            n => n.parse().ok(),
        };
        match which.and_then(|n: usize| args.get(n)) {
            Some(a) => {
                out += &a.to_string();
                rest = &rest[end + 1..];
            }
            None => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

/// `tr!("testo")` oppure `tr!("testo {}", valore)`.
#[macro_export]
macro_rules! tr {
    ($t:literal) => { $crate::translate($t) };
    ($t:literal, $($a:expr),+ $(,)?) => { $crate::fill(&$crate::translate($t), &[$(&$a as &dyn std::fmt::Display),+]) };
}
/// Segna un testo da tradurre più tardi con `translate`, per le tabelle costanti.
#[macro_export]
macro_rules! tr_later {
    ($t:literal) => { $t };
}

#[test]
fn fills_and_parses() {
    assert_eq!(fill("a {} b {}", &[&"{}", &2]), "a {} b 2");
    assert_eq!(fill("{1} {0} {x} {", &[&1, &2]), "2 1 {x} {");
    let t = parse("msgid \"\"\nmsgstr \"x\"\n\nmsgid \"a \\\"b\\\"\"\nmsgstr \"c\\nd\"\nmsgctxt \"x\"\nmsgid \"a \\\"b\\\"\"\nmsgstr \"no\"\n");
    assert_eq!((t.len(), t["a \"b\""].as_str()), (1, "c\nd"));
}
