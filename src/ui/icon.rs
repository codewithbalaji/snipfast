//! Icon glyphs from the embedded Fluent subset (assets/fonts/fluent-icons.txt is the source of the codepoints).
use eframe::egui::{Align2, Color32, FontFamily, FontId, Painter, Pos2};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Icon {
    pub ch: char,
    /// From the Filled font instead of the Regular one.
    pub filled: bool,
}

const fn regular(cp: u32) -> Icon {
    Icon {
        ch: char::from_u32(cp).unwrap(),
        filled: false,
    }
}
const fn filled(cp: u32) -> Icon {
    Icon {
        ch: char::from_u32(cp).unwrap(),
        filled: true,
    }
}

pub const ADD: Icon = regular(0xF109);
pub const CAMERA: Icon = regular(0xF254);
pub const VIDEO: Icon = regular(0xF84C);
pub const RECT: Icon = regular(0xEA09);
pub const WINDOW: Icon = regular(0xF8B5);
pub const FULL: Icon = regular(0xE684);
pub const FREE: Icon = regular(0xE756);
/// Drawn at `CHEVRON_SIZE`, not `ICON_SIZE` (it is the 12 px design).
pub const CHEVRON: Icon = regular(0xF2A1);
pub const DELAY0: Icon = regular(0xED8E);
pub const DELAY3: Icon = regular(0xED8A);
pub const DELAY5: Icon = regular(0xED88);
pub const DELAY10: Icon = regular(0xED84);
pub const TEXT_ACTIONS: Icon = regular(0xEA65);
pub const MORE: Icon = regular(0xE824);
pub const PEN: Icon = regular(0xE8D7);
pub const PEN_FILLED: Icon = filled(0xE8E9);
pub const HIGHLIGHTER: Icon = regular(0xF47C);
pub const HIGHLIGHTER_FILLED: Icon = filled(0xF480);
pub const ERASER: Icon = regular(0xE5E4);
pub const SHAPES: Icon = regular(0xF6AD);
pub const CROP: Icon = regular(0xE42B);
pub const CHECKMARK: Icon = regular(0xF294);
pub const DISMISS: Icon = regular(0xF369);
pub const UNDO: Icon = regular(0xF199);
pub const REDO: Icon = regular(0xF16E);
pub const SAVE: Icon = regular(0xF67F);
pub const COPY: Icon = regular(0xF32B);
pub const ELLIPSE: Icon = regular(0xF2BB);
pub const LINE: Icon = regular(0xF4E0);
pub const ARROW: Icon = regular(0xE12E);
pub const ABOUT: Icon = regular(0xF4A3);
pub const RECORD: Icon = filled(0xF66B);
pub const STOP: Icon = filled(0xF742);
pub const MIC: Icon = regular(0xE7F9);
pub const MIC_OFF: Icon = regular(0xE7FE);
pub const SPEAKER: Icon = regular(0xEB42);
pub const SPEAKER_OFF: Icon = regular(0xEB4F);
pub const SETTINGS: Icon = regular(0xF6A9);

/// Every icon with its manifest name (a test checks these against fluent-icons.txt; the gallery lists them).
#[allow(dead_code)]
pub const ALL: &[(&str, Icon)] = &[
    ("new", ADD),
    ("photo", CAMERA),
    ("video", VIDEO),
    ("rect", RECT),
    ("window", WINDOW),
    ("full", FULL),
    ("free", FREE),
    ("chevron", CHEVRON),
    ("delay0", DELAY0),
    ("delay3", DELAY3),
    ("delay5", DELAY5),
    ("delay10", DELAY10),
    ("text-actions", TEXT_ACTIONS),
    ("more", MORE),
    ("pen", PEN),
    ("pen-filled", PEN_FILLED),
    ("highlighter", HIGHLIGHTER),
    ("highlighter-filled", HIGHLIGHTER_FILLED),
    ("eraser", ERASER),
    ("shapes", SHAPES),
    ("crop", CROP),
    ("apply", CHECKMARK),
    ("cancel", DISMISS),
    ("undo", UNDO),
    ("redo", REDO),
    ("save", SAVE),
    ("copy", COPY),
    ("ellipse", ELLIPSE),
    ("line", LINE),
    ("arrow", ARROW),
    ("about", ABOUT),
    ("m61-record", RECORD),
    ("m61-stop", STOP),
    ("m61-mic", MIC),
    ("m61-mic-off", MIC_OFF),
    ("m61-speaker", SPEAKER),
    ("m61-speaker-off", SPEAKER_OFF),
    ("settings", SETTINGS),
];

pub const FAMILY_REGULAR: &str = "fluent";
pub const FAMILY_FILLED: &str = "fluent-filled";

pub fn font(icon: Icon, size: f32) -> FontId {
    let name = if icon.filled {
        FAMILY_FILLED
    } else {
        FAMILY_REGULAR
    };
    FontId::new(size, FontFamily::Name(name.into()))
}

/// Draws the glyph centred on `center` (the font's em box is its row height, so this centres the design box).
pub fn paint(p: &Painter, center: Pos2, icon: Icon, size: f32, color: Color32) {
    p.text(
        center,
        Align2::CENTER_CENTER,
        icon.ch,
        font(icon, size),
        color,
    );
}
