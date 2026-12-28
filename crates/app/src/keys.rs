//! Scorciatoie modificabili.
use crate::Main;
use crate::prefs::Prefs;
use planner_core::{Error, Result, tr, tr_later, translate};
use serde_json::Value;
use slint::Keys;

/// Chiave, nome, tasti iniziali, vale ovunque (menu) o solo nell'elenco.
pub const ACTIONS: [(&str, &str, &[&str], bool); 18] = [
    ("new", tr_later!("Nuova attività"), &["Control", "N"], true),
    ("sub", tr_later!("Nuova sottoattività"), &["Control", "Return"], true),
    ("next", tr_later!("Nuova attività accanto"), &["Return"], false),
    ("rename", tr_later!("Rinomina"), &["F2"], false),
    ("toggle", tr_later!("Segna come fatta"), &["Space"], false),
    ("delete", tr_later!("Elimina"), &["Delete"], false),
    ("up", tr_later!("Sposta su"), &["Control", "UpArrow"], false),
    ("down", tr_later!("Sposta giù"), &["Control", "DownArrow"], false),
    ("undo", tr_later!("Annulla"), &["Control", "Z"], false),
    ("redo", tr_later!("Ripeti"), &["Control", "Y"], false),
    ("find", tr_later!("Cerca"), &["Control", "F"], true),
    ("new-project", tr_later!("Nuovo progetto"), &["Control", "Shift", "N"], true),
    ("open", tr_later!("Apri workspace"), &["Control", "O"], true),
    ("settings", tr_later!("Impostazioni"), &["Control", "Comma"], true),
    ("zoom-in", tr_later!("Ingrandisci"), &["Control", "Plus"], true),
    ("zoom-out", tr_later!("Rimpicciolisci"), &["Control", "HyphenMinus"], true),
    ("zoom-reset", tr_later!("Dimensione normale"), &["Control", "Digit0"], true),
    ("save", tr_later!("Salva"), &["Control", "S"], true),
];

fn initial(i: usize) -> Keys {
    Keys::from_parts(ACTIONS[i].2.iter().copied()).expect("scorciatoia iniziale")
}

/// Tasti in uso. Un valore rovinato nel file torna a quello iniziale.
pub fn current(p: &Prefs, i: usize) -> Keys {
    let v = p.raw("keys")[ACTIONS[i].0].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>());
    v.and_then(|v| check(&v, ACTIONS[i].3).ok()).unwrap_or_else(|| initial(i))
}
pub fn changed(p: &Prefs, i: usize) -> bool {
    current(p, i) != initial(i)
}

/// Rifiuta ciò che impedirebbe di scrivere o di muoversi nell'app.
fn check(parts: &[&str], menu: bool) -> Result<Keys> {
    let bad = |m: String| Err(Error::Msg(m));
    let k = Keys::from_parts(parts.iter().copied()).map_err(|_| Error::Msg(tr!("combinazione non valida")))?;
    let v: Vec<&str> = k.to_parts().collect();
    let Some(key) = v.last().and_then(|x| x.chars().next()) else { return bad(tr!("combinazione non valida")) };
    let (ctrl, alt) = (v.contains(&"Control"), v.contains(&"Alt"));
    let function = ('\u{F704}'..='\u{F71B}').contains(&key);
    if ctrl && !alt && !v.contains(&"Shift") && "cvxa".contains(key) {
        return bad(tr!("questi tasti servono per copiare, incollare e selezionare il testo"));
    }
    if menu && !ctrl && !alt && !function {
        return bad(tr!("qui serve Ctrl, Alt o un tasto funzione: senza, non potresti più scrivere quel carattere"));
    }
    if !ctrl && !alt && ('\u{F700}'..='\u{F703}').contains(&key) {
        return bad(tr!("le frecce servono per muoversi nell'elenco"));
    }
    if matches!(key, '\t' | '\u{1b}' | '\u{19}') || (alt && key == '\u{F707}') {
        return bad(tr!("questo tasto è riservato"));
    }
    Ok(k)
}

/// Tasti appena premuti. `None`: solo un modificatore, si aspetta ancora.
pub fn from_event(text: &str, ctrl: bool, alt: bool, shift: bool) -> Option<Vec<String>> {
    let c = text.chars().next()?;
    if ('\u{10}'..='\u{18}').contains(&c) {
        return None;
    }
    // Con Ctrl alcuni sistemi mandano il codice di controllo invece della lettera.
    let c = if ctrl && ('\u{1}'..='\u{1a}').contains(&c) && !matches!(c, '\u{8}' | '\t' | '\n') { (c as u8 + b'a' - 1) as char } else { c };
    let mut v = vec![];
    if ctrl {
        v.push("Control".into());
    }
    if alt {
        v.push("Alt".into());
    }
    let special = c.is_control() || ('\u{F700}'..='\u{F8FF}').contains(&c) || c == ' ';
    if shift {
        // Su un simbolo lo Shift fa già parte del carattere, e cambia da tastiera a tastiera.
        v.push(if c.is_alphabetic() || special { "Shift" } else { "Shift?" }.into());
    }
    v.push(c.to_lowercase().to_string());
    Some(v)
}

pub fn set(p: &mut Prefs, id: &str, parts: Option<Vec<String>>) -> Result<()> {
    let Some(i) = ACTIONS.iter().position(|a| a.0 == id) else { return Ok(()) };
    let mut all = p.raw("keys").as_object().cloned().unwrap_or_default();
    let new = match &parts {
        Some(v) => check(&v.iter().map(String::as_str).collect::<Vec<_>>(), ACTIONS[i].3)?,
        None => initial(i),
    };
    // Lo Shift facoltativo dei simboli non distingue due scorciatoie.
    let same = |k: &Keys| k.to_parts().filter(|x| *x != "Shift?").map(String::from).collect::<Vec<_>>();
    if let Some(j) = (0..ACTIONS.len()).find(|&j| j != i && same(&current(p, j)) == same(&new)) {
        return Err(Error::Msg(tr!("{} è già usata per «{}»", show(&new), translate(ACTIONS[j].1))));
    }
    match parts {
        Some(v) => all.insert(id.into(), v.into()),
        None => all.remove(id),
    };
    p.set("keys", all);
    Ok(())
}

pub fn show(k: &Keys) -> String {
    let name = |x: &str| match x {
        "Control" => "Ctrl".into(),
        "Shift" => tr!("Maiusc"),
        "\n" => tr!("Invio"),
        " " => tr!("Spazio"),
        "\u{7f}" => tr!("Canc"),
        "\u{8}" => "Backspace".into(),
        "\u{F700}" => tr!("Freccia su"),
        "\u{F701}" => tr!("Freccia giù"),
        "\u{F702}" => tr!("Freccia sinistra"),
        "\u{F703}" => tr!("Freccia destra"),
        "\u{F727}" => "Ins".into(),
        "\u{F729}" => tr!("Inizio"),
        "\u{F72B}" => tr!("Fine"),
        "\u{F72C}" => tr!("Pag su"),
        "\u{F72D}" => tr!("Pag giù"),
        x => match x.chars().next() {
            Some(c @ '\u{F704}'..='\u{F71B}') => format!("F{}", c as u32 - 0xF703),
            _ => x.to_uppercase(),
        },
    };
    k.to_parts().filter(|x| *x != "Shift?").map(name).collect::<Vec<_>>().join("+")
}

/// Mentre si sceglie una combinazione (`off`) nessuna scorciatoia deve scattare.
pub fn apply(ui: &Main, p: &Prefs, off: bool) {
    for (i, a) in ACTIONS.iter().enumerate() {
        let k = if off { Keys::default() } else { current(p, i) };
        let t = slint::SharedString::from(format!(" ({})", show(&current(p, i))));
        match a.0 {
            "new" => ui.set_k_new(k),
            "sub" => ui.set_k_sub(k),
            "next" => ui.set_k_next(k),
            "rename" => {
                ui.set_k_rename(k);
                ui.set_t_rename(t);
            }
            "toggle" => ui.set_k_toggle(k),
            "delete" => {
                ui.set_k_delete(k);
                ui.set_t_delete(t);
            }
            "up" => ui.set_k_up(k),
            "down" => ui.set_k_down(k),
            "undo" => {
                ui.set_k_undo(k);
                ui.set_t_undo(t);
            }
            "redo" => {
                ui.set_k_redo(k);
                ui.set_t_redo(t);
            }
            "find" => ui.set_k_find(k),
            "new-project" => ui.set_k_new_project(k),
            "open" => ui.set_k_open(k),
            "settings" => ui.set_k_settings(k),
            "zoom-in" => ui.set_k_zoom_in(k),
            "zoom-out" => ui.set_k_zoom_out(k),
            "save" => {
                ui.set_k_save(k);
                ui.set_t_save(t);
            }
            _ => ui.set_k_zoom_reset(k),
        }
    }
}

#[test]
fn rules_for_new_keys() {
    let mut p = Prefs::default();
    let press = |t: &str, c, a, s| from_event(t, c, a, s);
    assert_eq!(press("\u{11}", true, false, false), None);
    assert!(set(&mut p, "new", press("n", false, false, false)).is_err(), "una lettera sola bloccherebbe la scrittura");
    assert!(set(&mut p, "new", press("c", true, false, false)).is_err());
    assert!(set(&mut p, "new", press("f", true, false, false)).unwrap_err().to_string().contains("Cerca"));
    set(&mut p, "new", press("\u{F708}", false, false, false)).unwrap();
    assert_eq!(show(&current(&p, 0)), "F5");
    set(&mut p, "find", press("N", true, false, false)).unwrap();
    assert!(set(&mut p, "new", None).is_err(), "Ctrl+N ora è di Cerca");
    set(&mut p, "find", None).unwrap();
    set(&mut p, "new", None).unwrap();
    assert!((0..ACTIONS.len()).all(|i| !changed(&p, i)));
    assert!(set(&mut p, "zoom-in", press("0", true, false, false)).is_err());
    assert_eq!(show(&current(&p, 14)), "Ctrl++");
}
