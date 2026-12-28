//! Temi: due di serie più quelli creati dall'utente. Qui si calcolano i colori dell'interfaccia.
use crate::prefs::Prefs;
use crate::{Main, Theme, model};
use planner_core::{Error, Result, clean_line, tr, tr_later};
use serde_json::{Value, json};
use slint::{Color, ComponentHandle};

/// Chiave, nome, chiaro, scuro.
pub const COLORS: [(&str, &str, u32, u32); 20] = [
    ("bg", tr_later!("Sfondo"), 0xffffff, 0x1b1f27),
    ("panel", tr_later!("Pannelli"), 0xf6f9fd, 0x14171d),
    ("text", tr_later!("Testo"), 0x1f2937, 0xe5e9f0),
    ("dim", tr_later!("Testo secondario"), 0x64748b, 0x9aa7b8),
    ("line", tr_later!("Linee"), 0xe2e8f0, 0x323a47),
    ("accent", tr_later!("Colore principale"), 0x1667d9, 0x5aa2ff),
    ("sel", tr_later!("Selezione"), 0xdbeafe, 0x24406b),
    ("hover", tr_later!("Passaggio del mouse"), 0xeef4fc, 0x262d39),
    ("ok", tr_later!("Positivo"), 0x16a34a, 0x3ecf72),
    ("bad", tr_later!("Errore"), 0xdc2626, 0xff6b6b),
    ("warn", tr_later!("Avviso"), 0xf59e0b, 0xfbb040),
    ("s0", tr_later!("Da fare"), 0x94a3b8, 0x8592a5),
    ("s1", tr_later!("In corso"), 0x2b8cee, 0x5aa9ff),
    ("s2", tr_later!("Bloccata"), 0xdc2626, 0xff6b6b),
    ("s3", tr_later!("Completata"), 0x16a34a, 0x3ecf72),
    ("s4", tr_later!("Annullata"), 0xcbd5e1, 0x56606f),
    ("p1", tr_later!("Bassa"), 0x15803d, 0x5fd48a),
    ("p2", tr_later!("Media"), 0x92580a, 0xf3b95f),
    ("p3", tr_later!("Alta"), 0xc81e1e, 0xff8a8a),
    ("p4", tr_later!("Critica"), 0x7f1010, 0xffb3b3),
];
pub const ACCENTS: [u32; 8] = [0x1667d9, 0x0f766e, 0x15803d, 0xb45309, 0xdc2626, 0xbe185d, 0x7c3aed, 0x475569];

#[derive(Clone, PartialEq, Debug)]
pub struct Look {
    pub dark: bool,
    pub c: [u32; COLORS.len()],
}

pub fn index(key: &str) -> Option<usize> {
    COLORS.iter().position(|c| c.0 == key)
}
pub fn hex(c: u32) -> String {
    format!("#{c:06x}")
}
pub fn parse_hex(t: &str) -> Result<u32> {
    let h = t.trim().trim_start_matches('#');
    let h = if h.len() == 3 { h.chars().flat_map(|c| [c, c]).collect() } else { h.to_string() };
    match u32::from_str_radix(&h, 16) {
        Ok(n) if h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()) => Ok(n),
        _ => Err(Error::Msg(tr!("colore non valido: {} (esempio: #1667d9)", clean_line(t)))),
    }
}
pub fn from_hsv(t: &str) -> Option<u32> {
    let v: Vec<f32> = t.split(' ').filter_map(|x| x.parse().ok()).collect();
    let [h, s, b] = v[..] else { return None };
    let c = Color::from_hsva(h, s / 100.0, b / 100.0, 1.0);
    Some((c.red() as u32) << 16 | (c.green() as u32) << 8 | c.blue() as u32)
}
/// Ruota di tinte: rosso a destra, si gira in senso antiorario, bianco al centro.
pub fn wheel() -> slint::Image {
    const D: u32 = 480;
    let r = D as f32 / 2.0;
    let mut b = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(D, D);
    for (i, p) in b.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % D) as f32 + 0.5 - r, r - (i as u32 / D) as f32 - 0.5);
        let d = x.hypot(y);
        let c = Color::from_hsva(y.atan2(x).to_degrees().rem_euclid(360.0), (d / r).min(1.0), 1.0, 1.0);
        // Bordo sfumato su un pixel.
        *p = slint::Rgba8Pixel::new(c.red(), c.green(), c.blue(), ((r - d).clamp(0.0, 1.0) * 255.0) as u8);
    }
    slint::Image::from_rgba8(b)
}
fn rgb(c: u32) -> [f32; 3] {
    [16, 8, 0].map(|s| (c >> s & 255) as f32)
}
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let (a, b) = (rgb(a), rgb(b));
    (0..3).fold(0, |o, i| o << 8 | (a[i] * t + b[i] * (1.0 - t)).round() as u32)
}
/// Contrasto secondo WCAG, da 1 a 21.
pub fn contrast(a: u32, b: u32) -> f32 {
    let l = |c: u32| {
        let v = rgb(c).map(|x| x / 255.0).map(|x| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) });
        0.2126 * v[0] + 0.7152 * v[1] + 0.0722 * v[2] + 0.05
    };
    let (a, b) = (l(a), l(b));
    if a > b { a / b } else { b / a }
}

impl Look {
    pub fn basic(dark: bool) -> Look {
        Look { dark, c: COLORS.map(|c| if dark { c.3 } else { c.2 }) }
    }
    pub fn get(&self, k: &str) -> u32 {
        self.c[index(k).expect(k)]
    }
    pub fn put(&mut self, k: &str, v: u32) {
        self.c[index(k).expect(k)] = v;
    }
    pub fn to_json(&self, name: &str) -> Value {
        let c: serde_json::Map<String, Value> = COLORS.iter().zip(self.c).map(|(k, v)| (k.0.into(), hex(v).into())).collect();
        json!({"name": name, "dark": self.dark, "colors": c})
    }
    /// I colori mancanti o sbagliati restano quelli di serie.
    pub fn from_json(v: &Value) -> Option<(String, Look)> {
        let name: String = clean_line(v["name"].as_str()?).trim().chars().take(40).collect();
        let mut l = Look::basic(v["dark"].as_bool().unwrap_or(false));
        let c = v["colors"].as_object()?;
        for (i, k) in COLORS.iter().enumerate() {
            if let Some(x) = c.get(k.0).and_then(Value::as_str).and_then(|x| parse_hex(x).ok()) {
                l.c[i] = x;
            }
        }
        (!name.is_empty()).then_some((name, l))
    }

    /// Tema scelto, con il colore principale cambiato a parte.
    pub fn chosen(p: &Prefs, sys_dark: bool) -> Look {
        let t = p.text("theme");
        let mut l = match t.as_str() {
            "dark" => Look::basic(true),
            "system" => Look::basic(sys_dark),
            t => custom(p).into_iter().find(|x| t.strip_prefix("custom:") == Some(&x.0)).map_or(Look::basic(false), |x| x.1),
        };
        if let Ok(a) = parse_hex(&p.text("accent")) {
            // Sullo scuro la stessa tinta va schiarita per restare leggibile.
            let a = if l.dark { mix(a, 0xffffff, 0.62) } else { a };
            l.put("accent", a);
            l.put("sel", mix(a, l.get("bg"), if l.dark { 0.32 } else { 0.17 }));
            l.put("hover", mix(a, l.get("bg"), if l.dark { 0.12 } else { 0.07 }));
        }
        l
    }

    /// Aiuti dell'accessibilità, sopra qualunque tema.
    pub fn helped(mut self, p: &Prefs) -> Look {
        if p.on("colorblind") {
            // Colori di Okabe e Ito: si distinguono con ogni forma comune di daltonismo.
            let v = if self.dark { [0x56b4e9, 0xe69f00, 0x4f9fe0] } else { [0x3a9bd6, 0xd55e00, 0x0072b2] };
            for (k, c) in [("s1", v[0]), ("s2", v[1]), ("s3", v[2]), ("ok", v[2]), ("bad", v[1]), ("p1", v[2]), ("p3", v[1])] {
                self.put(k, c);
            }
        }
        if p.on("contrast") {
            let (bg, fg) = if self.dark { (0x000000, 0xffffff) } else { (0xffffff, 0x000000) };
            for (k, c) in [("bg", bg), ("text", fg), ("panel", mix(fg, bg, 0.05)), ("dim", mix(fg, bg, 0.78)), ("line", mix(fg, bg, 0.5)), ("hover", mix(fg, bg, 0.12))] {
                self.put(k, c);
            }
            self.put("sel", mix(self.get("accent"), bg, 0.28));
        }
        self
    }

    /// Coppie di colori difficili da leggere.
    pub fn problems(&self) -> Vec<String> {
        [("text", "bg", 4.5), ("text", "panel", 4.5), ("text", "sel", 4.5), ("dim", "bg", 4.0), ("dim", "panel", 4.0)].iter().filter_map(|(a, b, min)| {
            let k = contrast(self.get(a), self.get(b));
            let name = |k: &str| planner_core::translate(COLORS[index(k).expect(k)].1).to_lowercase();
            (k < *min).then(|| tr!("Attenzione: {} su {} si legge male (contrasto {}, meglio almeno {}).", name(a), name(b), format!("{k:.1}"), min))
        }).collect()
    }

    pub fn apply(&self, ui: &Main, p: &Prefs) {
        let g = ui.global::<Theme>();
        let col = |c: u32| Color::from_argb_encoded(0xff00_0000 | c);
        let c = |k: &str| col(self.get(k));
        let bg = self.get("bg");
        g.set_bg(c("bg"));
        g.set_text(c("text"));
        g.set_dim(c("dim"));
        g.set_faint(col(mix(self.get("dim"), bg, 0.7)));
        g.set_line(c("line"));
        g.set_panel(c("panel"));
        g.set_blue(c("accent"));
        g.set_on_blue(col(if contrast(self.get("accent"), 0xffffff) >= 3.0 { 0xffffff } else { 0x10141b }));
        g.set_sel(c("sel"));
        g.set_hover(c("hover"));
        g.set_green(c("ok"));
        g.set_red(c("bad"));
        g.set_orange(c("warn"));
        let list = |k: [&str; 5]| model(k.map(|k| if k == "dim" { c("dim") } else { c(k) }).to_vec());
        g.set_status_color(list(["s0", "s1", "s2", "s3", "s4"]));
        g.set_prio_fg(list(["dim", "p1", "p2", "p3", "p4"]));
        let pale = |k: &str, t: f32| col(mix(self.get(k), bg, t));
        g.set_prio_bg(model(vec![Color::default(), pale("p1", 0.15), pale("p2", 0.17), pale("p3", 0.14), pale("p4", 0.32)]));
        let k = if self.dark { [0xb39dff, 0xff6b6b, 0x4dd0e1, 0xe0b070] } else { [0x7c3aed, 0xdc2626, 0x0891b2, 0x92580a] };
        g.set_kind_color(model(std::iter::once(c("dim")).chain(k.map(col)).collect()));
        let fs = p.num("size") as f32;
        g.set_fs(fs);
        g.set_row([28.0, 34.0, 42.0_f32][p.num("density") as usize].max(fs * 1.9));
        g.set_r([0.0, 6.0, 11.0][p.num("radius") as usize]);
        let font = p.text("font");
        let note = p.text("note_font");
        g.set_note_font(if note.is_empty() { &font } else { &note }.into());
        ui.set_font(font.into());
        g.set_zebra(p.on("zebra"));
        g.set_guides(p.on("guides"));
        g.set_strong_focus(p.on("strong_focus"));
        g.set_done_style(p.num("done") as i32);
        ui.set_scheme(match p.text("theme").as_str() {
            "system" => 0,
            _ if self.dark => 2,
            _ => 1,
        });
        ui.invoke_apply_scheme();
        // I controlli di serie prendono la tinta dal colore di sistema: qui diventa quello del tema.
        i_slint_core::window::WindowInner::from_pub(ui.window()).context().set_accent_color(c("accent"));
    }
}

pub fn custom(p: &Prefs) -> Vec<(String, Look)> {
    p.list("themes").iter().filter_map(Look::from_json).collect()
}
pub fn save_custom(p: &mut Prefs, v: &[(String, Look)]) {
    p.set("themes", v.iter().map(|(n, l)| l.to_json(n)).collect::<Vec<_>>());
}

#[test]
fn themes_are_readable_and_survive_bad_files() {
    for dark in [false, true] {
        assert_eq!(Look::basic(dark).problems(), Vec::<String>::new());
        for a in ACCENTS {
            let mut p = Prefs::default();
            p.set("accent", hex(a));
            p.set("theme", if dark { "dark" } else { "light" });
            for extra in ["", "contrast", "colorblind"] {
                if !extra.is_empty() {
                    p.set(extra, true);
                }
                assert_eq!(Look::chosen(&p, false).helped(&p).problems(), Vec::<String>::new(), "{a:x} {dark} {extra}");
            }
        }
    }
    let l = Look::basic(true);
    assert_eq!(Look::from_json(&l.to_json("Mio")), Some(("Mio".into(), l)));
    assert!(Look::from_json(&json!({"name": "\u{202E}", "colors": {}})).is_none());
    let (_, odd) = Look::from_json(&json!({"name": "x", "colors": {"bg": "rosso", "text": "#FFF", "boh": 1}})).unwrap();
    assert_eq!((odd.get("bg"), odd.get("text")), (0xffffff, 0xffffff));
    assert!(!odd.problems().is_empty());
    assert_eq!(from_hsv("0 100 100"), Some(0xff0000));
    assert!(parse_hex("+12345").is_err() && parse_hex("#12").is_err());
}
