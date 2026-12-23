//! Colours close to Rider's dark theme.
use crate::lexer::{Lang, Tok, lex};
use crate::project::Kind;
use eframe::egui::{self, Color32, FontId, text::LayoutJob, text::TextFormat};

const fn c(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}
pub const EDITOR: Color32 = c(0x1E1F22);
pub const PANEL: Color32 = c(0x2B2D30);
pub const LINE: Color32 = c(0x26282E);
pub const BORDER: Color32 = c(0x1E1F22);
pub const SELECT: Color32 = c(0x2E436E);
pub const ACCENT: Color32 = c(0x3574F0);
pub const TEXT: Color32 = c(0xBCBEC4);
pub const DIM: Color32 = c(0x7A7E85);
pub const RED: Color32 = c(0xF75464);
pub const YELLOW: Color32 = c(0xF2C55C);
pub const GREEN: Color32 = c(0x5FAD65);
pub const BLUE: Color32 = c(0x56A8F5);
pub const PURPLE: Color32 = c(0xC77DBB);
pub const ORANGE: Color32 = c(0xCF8E6D);
pub const TEAL: Color32 = c(0x2AACB8);
pub const CODE: FontId = FontId::monospace(14.0);

pub fn token(t: Tok) -> Color32 {
    match t {
        Tok::Keyword => ORANGE,
        Tok::Func => BLUE,
        Tok::Type => c(0x6FAFBD),
        Tok::Str => c(0x6AAB73),
        Tok::Num => TEAL,
        Tok::Comment => DIM,
        Tok::Anno => c(0xB3AE60),
        Tok::NodePath => c(0x8FBC5A),
        Tok::Ident | Tok::Punct => TEXT,
    }
}

/// Letter and colour shown in front of a suggestion.
pub fn badge(k: Kind) -> (&'static str, Color32) {
    match k {
        Kind::Func => ("f", BLUE),
        Kind::Stub => ("o", BLUE),
        Kind::Var => ("v", ORANGE),
        Kind::Const => ("c", PURPLE),
        Kind::Signal => ("s", YELLOW),
        Kind::Class => ("C", TEAL),
        Kind::Node => ("N", GREEN),
        Kind::Action => ("A", YELLOW),
        Kind::File => ("F", DIM),
        Kind::Group => ("G", GREEN),
        Kind::Keyword => ("k", DIM),
    }
}

pub fn highlight(text: &str, lang: Lang) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut push = |s: &str, color| {
        if !s.is_empty() {
            job.append(s, 0.0, TextFormat::simple(CODE, color));
        }
    };
    let mut at = 0;
    for (r, t) in lex(text, lang) {
        push(&text[at..r.start], TEXT);
        push(&text[r.clone()], token(t));
        at = r.end;
    }
    push(&text[at..], TEXT);
    job
}

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let windir = std::env::var("WINDIR").unwrap_or_default();
    for (file, family) in [("segoeui.ttf", egui::FontFamily::Proportional), ("consola.ttf", egui::FontFamily::Monospace)] {
        if let Ok(b) = std::fs::read(std::path::Path::new(&windir).join("Fonts").join(file)) {
            fonts.font_data.insert(file.into(), std::sync::Arc::new(egui::FontData::from_owned(b)));
            fonts.families.get_mut(&family).unwrap().insert(0, file.into());
        }
    }
    // Symbols the two fonts above lack.
    if let Ok(b) = std::fs::read(std::path::Path::new(&windir).join("Fonts/seguisym.ttf")) {
        fonts.font_data.insert("symbols".into(), std::sync::Arc::new(egui::FontData::from_owned(b)));
        fonts.families.values_mut().for_each(|f| f.push("symbols".into()));
    }
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.extreme_bg_color = EDITOR;
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = SELECT;
        v.hyperlink_color = BLUE;
        v.widgets.noninteractive.bg_stroke.color = BORDER;
        v.widgets.inactive.weak_bg_fill = PANEL;
        v.widgets.hovered.weak_bg_fill = c(0x393B40);
        v.widgets.active.weak_bg_fill = SELECT;
        s.spacing.item_spacing = egui::vec2(6.0, 3.0);
    });
}
