//! The pause menu: play, new game, load, save, rendering options, controls, quit.

use crate::game::View;
use crate::save::{colors_name, slot_name, view_name, Display, SaveInfo, Settings, SLOTS};
use crate::term::{Charset, ColorMode, Glyph, TextLayer};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Main,
    NewGame,
    Load,
    Save,
    Rendering,
    Controls,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MenuKey {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Back,
}

/// What the main loop should do after a key press in the menu.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    None,
    Resume,
    NewGame { new_city: bool },
    Load(usize),
    Save(usize),
    Settings(Settings),
    Quit,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Item {
    Do(Command),
    Goto(Page),
    Display,
    Quality,
    Look,
    Charset,
    View,
    Colors,
    Minimap,
    CarDamage,
    /// Shown but not selectable (empty load slot, text on the controls page).
    Info,
    Back,
}

pub struct Menu {
    pub page: Page,
    sel: usize,
    /// Whether the player has started playing (changes "Play" to "Resume").
    pub started: bool,
    pub slots: Vec<Option<SaveInfo>>,
    /// One-line feedback such as "Saved to Slot 2".
    pub note: String,
}

const CONTROLS: [&str; 16] = [
    "Arrows      drive / walk",
    "Space       handbrake / fire",
    "F           fire",
    "1 2 3 W     choose weapon",
    "E Enter     get in / out of any car nearby",
    "H           horn",
    "M           minimap",
    "V Tab       isometric / first person",
    "C           character set / ASCII look",
    "N           day / night",
    "R           rotate camera",
    "+ -         zoom",
    "Esc         this menu",
    "F11         full screen (3D window)",
    "Q           quit (autosaves)",
    "",
];

impl Menu {
    pub fn new() -> Menu {
        Menu {
            page: Page::Main,
            sel: 0,
            started: false,
            slots: vec![None; SLOTS + 1],
            note: String::new(),
        }
    }

    pub fn open(&mut self, slots: Vec<Option<SaveInfo>>) {
        self.page = Page::Main;
        self.sel = 0;
        self.slots = slots;
        self.note.clear();
    }

    fn items(&self, s: &Settings, now: u64) -> Vec<(String, Item)> {
        match self.page {
            Page::Main => vec![
                (
                    if self.started { "Resume" } else { "Play" }.into(),
                    Item::Do(Command::Resume),
                ),
                ("New game".into(), Item::Goto(Page::NewGame)),
                ("Load game".into(), Item::Goto(Page::Load)),
                ("Save game".into(), Item::Goto(Page::Save)),
                ("Rendering".into(), Item::Goto(Page::Rendering)),
                (
                    format!("Car damage   < {} >", if s.car_damage { "on" } else { "off" }),
                    Item::CarDamage,
                ),
                ("Controls".into(), Item::Goto(Page::Controls)),
                ("Quit".into(), Item::Do(Command::Quit)),
            ],
            Page::NewGame => vec![
                ("In this city".into(), Item::Do(Command::NewGame { new_city: false })),
                (
                    "In a new random city".into(),
                    Item::Do(Command::NewGame { new_city: true }),
                ),
                ("Back".into(), Item::Back),
            ],
            Page::Load | Page::Save => {
                let first = if self.page == Page::Load { 0 } else { 1 };
                let mut v: Vec<(String, Item)> = (first..=SLOTS)
                    .map(|slot| {
                        let info = self.slots.get(slot).cloned().flatten();
                        let label = match &info {
                            Some(i) => format!("{:<9} {}", slot_name(slot), i.describe(now)),
                            None => format!("{:<9} empty", slot_name(slot)),
                        };
                        let item = match (self.page, info.is_some()) {
                            (Page::Load, false) => Item::Info,
                            (Page::Load, true) => Item::Do(Command::Load(slot)),
                            _ => Item::Do(Command::Save(slot)),
                        };
                        (label, item)
                    })
                    .collect();
                v.push(("Back".into(), Item::Back));
                v
            }
            Page::Rendering => {
                let mut v = Vec::new();
                if cfg!(feature = "gpu") {
                    v.push((format!("Display      < {} >", s.display.name()), Item::Display));
                }
                v.push((format!("View         < {} >", view_name(s.view)), Item::View));
                // Only what matters for the current display.
                if s.display == Display::Window {
                    v.push((format!("Quality      < {} >", s.quality.name()), Item::Quality));
                    v.push((format!("Look         < {} >", s.look.name()), Item::Look));
                } else {
                    v.push((format!("Characters   < {} >", s.charset.name()), Item::Charset));
                    v.push((format!("Colours      < {} >", colors_name(s.colors)), Item::Colors));
                }
                let map = if s.minimap { "on" } else { "off" };
                v.push((format!("Minimap      < {map} >"), Item::Minimap));
                v.push(("Back".into(), Item::Back));
                v
            }
            Page::Controls => {
                let mut v: Vec<(String, Item)> = CONTROLS.iter().map(|l| (l.to_string(), Item::Info)).collect();
                v.push(("Back".into(), Item::Back));
                v
            }
        }
    }

    fn selectable(item: &Item) -> bool {
        !matches!(item, Item::Info)
    }

    fn title(&self) -> &'static str {
        match self.page {
            Page::Main => "WINTER CITY",
            Page::NewGame => "New game",
            Page::Load => "Load game",
            Page::Save => "Save game",
            Page::Rendering => "Rendering",
            Page::Controls => "Controls",
        }
    }

    fn goto(&mut self, page: Page, s: &Settings, now: u64) {
        self.page = page;
        self.sel = 0;
        let items = self.items(s, now);
        // Start on the first item that can be chosen.
        self.sel = items.iter().position(|i| Self::selectable(&i.1)).unwrap_or(0);
    }

    /// Handle a key. `now` is the Unix time, used to describe save ages.
    pub fn key(&mut self, k: MenuKey, s: &Settings, now: u64) -> Command {
        let items = self.items(s, now);
        let n = items.len();
        self.sel = self.sel.min(n - 1);
        let step = |sel: usize, d: isize| (sel as isize + d).rem_euclid(n as isize) as usize;
        match k {
            MenuKey::Up | MenuKey::Down => {
                let d = if k == MenuKey::Up { -1 } else { 1 };
                let mut i = step(self.sel, d);
                while !Self::selectable(&items[i].1) && i != self.sel {
                    i = step(i, d);
                }
                self.sel = i;
                Command::None
            }
            MenuKey::Back => {
                if self.page == Page::Main {
                    Command::Resume
                } else {
                    self.goto(Page::Main, s, now);
                    Command::None
                }
            }
            MenuKey::Left | MenuKey::Right | MenuKey::Enter => {
                let back = k == MenuKey::Left;
                let mut next = *s;
                match items[self.sel].1 {
                    Item::Display => {
                        next.display = match s.display {
                            Display::Terminal => Display::Window,
                            Display::Window => Display::Terminal,
                        };
                        Command::Settings(next)
                    }
                    Item::Look => {
                        next.look = s.look.step(if back { -1 } else { 1 });
                        Command::Settings(next)
                    }
                    Item::CarDamage => {
                        next.car_damage = !s.car_damage;
                        Command::Settings(next)
                    }
                    Item::Minimap => {
                        next.minimap = !s.minimap;
                        Command::Settings(next)
                    }
                    Item::Quality => {
                        next.quality = s.quality.step(if back { -1 } else { 1 });
                        Command::Settings(next)
                    }
                    Item::Charset => {
                        next.charset = if back {
                            prev_charset(s.charset)
                        } else {
                            s.charset.next()
                        };
                        Command::Settings(next)
                    }
                    Item::View => {
                        next.view = if s.view == View::Iso { View::First } else { View::Iso };
                        Command::Settings(next)
                    }
                    Item::Colors => {
                        next.colors = match s.colors {
                            ColorMode::TrueColor => ColorMode::Ansi256,
                            ColorMode::Ansi256 => ColorMode::TrueColor,
                        };
                        Command::Settings(next)
                    }
                    _ if k != MenuKey::Enter => Command::None,
                    Item::Do(c) => c,
                    Item::Goto(p) => {
                        self.note.clear();
                        self.goto(p, s, now);
                        Command::None
                    }
                    Item::Back => {
                        self.goto(Page::Main, s, now);
                        Command::None
                    }
                    Item::Info => Command::None,
                }
            }
        }
    }

    /// Draw the menu box centred on a `cols` x `rows` screen.
    pub fn draw(&self, s: &Settings, now: u64, cols: usize, rows: usize) -> TextLayer {
        const BG: [u8; 3] = [16, 24, 48];
        const FG: [u8; 3] = [210, 220, 235];
        const DIM: [u8; 3] = [120, 130, 150];
        const BORDER: [u8; 3] = [150, 180, 230];
        const SEL_BG: [u8; 3] = [235, 200, 90];
        const SEL_FG: [u8; 3] = [20, 20, 30];
        let items = self.items(s, now);
        let mut layer = TextLayer::new(cols, rows);
        let inner = items.iter().map(|i| i.0.chars().count()).max().unwrap_or(10).max(30) + 4;
        let w = (inner + 2).min(cols);
        let h = (items.len() + 6).min(rows);
        let x0 = (cols - w) / 2;
        let y0 = (rows - h) / 2;
        let glyph = |ch, fg, bg| Glyph {
            ch,
            fg: Some(fg),
            bg: Some(bg),
        };
        for y in 0..h {
            for x in 0..w {
                let ch = match (x, y) {
                    (0, 0) => '┌',
                    (x, 0) if x == w - 1 => '┐',
                    (0, y) if y == h - 1 => '└',
                    (x, y) if x == w - 1 && y == h - 1 => '┘',
                    (_, y) if y == 0 || y == h - 1 => '─',
                    (x, _) if x == 0 || x == w - 1 => '│',
                    _ => ' ',
                };
                let fg = if ch == ' ' { FG } else { BORDER };
                layer.put(x0 + x, y0 + y, glyph(ch, fg, BG));
            }
        }
        let title = format!(" {} ", self.title());
        let tx = x0 + (w.saturating_sub(title.chars().count())) / 2;
        layer.text(tx, y0, &title, SEL_BG, BG);
        for (i, (label, item)) in items.iter().enumerate() {
            let y = y0 + 2 + i;
            if y + 2 >= y0 + h {
                break;
            }
            let selected = i == self.sel;
            let (fg, bg) = if selected {
                (SEL_FG, SEL_BG)
            } else if Self::selectable(item) {
                (FG, BG)
            } else {
                (DIM, BG)
            };
            // The marker keeps the selection visible in the colourless mono mode.
            let marker = if selected { "> " } else { "  " };
            let line = format!("{marker}{label:<width$}", width = inner - 4);
            layer.text(x0 + 2, y, &line, fg, bg);
        }
        let hint = if self.note.is_empty() {
            "Up/Down choose  Enter select  Esc back".to_string()
        } else {
            self.note.clone()
        };
        let hint: String = hint.chars().take(w.saturating_sub(4)).collect();
        layer.text(
            x0 + 2,
            y0 + h - 2,
            &hint,
            if self.note.is_empty() { DIM } else { SEL_BG },
            BG,
        );
        layer
    }
}

fn prev_charset(cs: Charset) -> Charset {
    let mut c = cs;
    while c.next() != cs {
        c = c.next();
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::Quality;

    fn press(m: &mut Menu, keys: &[MenuKey]) -> Command {
        let s = Settings::default();
        let mut last = Command::None;
        for &k in keys {
            last = m.key(k, &s, 0);
        }
        last
    }

    #[test]
    fn main_menu_commands() {
        use MenuKey::*;
        let mut m = Menu::new();
        assert_eq!(press(&mut m, &[Enter]), Command::Resume);
        assert_eq!(press(&mut m, &[Up, Enter]), Command::Quit, "wraps around to Quit");
        let mut m = Menu::new();
        assert_eq!(
            press(&mut m, &[Down, Enter, Down, Enter]),
            Command::NewGame { new_city: true }
        );
        assert_eq!(
            press(&mut m, &[Back, Back]),
            Command::Resume,
            "Esc on the main page resumes"
        );
    }

    #[test]
    fn load_skips_empty_slots_and_save_uses_any() {
        use MenuKey::*;
        let mut m = Menu::new();
        let info = SaveInfo {
            saved: 0,
            hour: 12.0,
            in_car: true,
            seed: 1,
        };
        m.slots = vec![None, None, None, Some(info), None, None];
        // Main -> Load game: the cursor lands on the only filled slot.
        assert_eq!(press(&mut m, &[Down, Down, Enter, Enter]), Command::Load(3));
        let mut m = Menu::new();
        assert_eq!(press(&mut m, &[Down, Down, Down, Enter, Down, Enter]), Command::Save(2));
    }

    #[test]
    fn rendering_options_cycle() {
        use MenuKey::*;
        let mut m = Menu::new();
        let s = Settings::default();
        for k in [Down, Down, Down, Down, Enter] {
            m.key(k, &s, 0);
        }
        assert_eq!(m.page, Page::Rendering);
        let settings = |m: &mut Menu, k, s: &Settings| match m.key(k, s, 0) {
            Command::Settings(n) => n,
            c => panic!("expected settings, got {c:?}"),
        };
        if cfg!(feature = "gpu") {
            let w = settings(&mut m, Right, &s);
            assert_ne!(w.display, s.display);
            m.key(Down, &s, 0);
        }
        // The rest is checked for the terminal, whatever the default is.
        let s = Settings {
            display: Display::Terminal,
            ..s
        };
        assert_eq!(settings(&mut m, Enter, &s).view, View::First);
        m.key(Down, &s, 0);
        assert_eq!(settings(&mut m, Right, &s).charset, Charset::Mono);
        assert_eq!(settings(&mut m, Left, &s).charset, Charset::Shade);
        let w = Settings {
            display: Display::Window,
            ..s
        };
        assert_eq!(
            settings(&mut m, Right, &w).quality,
            Quality::High,
            "same row in the window"
        );
    }

    #[test]
    fn car_damage_is_off_until_switched_on_in_the_main_menu() {
        use MenuKey::*;
        assert!(!Settings::default().car_damage);
        let mut m = Menu::new();
        match press(&mut m, &[Down, Down, Down, Down, Down, Enter]) {
            Command::Settings(s) => assert!(s.car_damage),
            c => panic!("expected settings, got {c:?}"),
        }
    }

    #[test]
    fn draws_a_centred_box() {
        let m = Menu::new();
        let layer = m.draw(&Settings::default(), 0, 80, 30);
        let text: String = layer.cells.iter().map(|c| c.map_or(' ', |g| g.ch)).collect();
        assert!(text.contains("WINTER CITY"));
        assert!(text.contains("> Play"));
        assert!(text.contains("Load game"));
        assert!(layer.cells[0].is_none(), "corners of the screen stay transparent");
        // Tiny screens don't panic.
        m.draw(&Settings::default(), 0, 12, 5);
    }
}
