//! Everything the terminal and the 3D window have in common: options, the
//! running game, the menu, settings, saves and what each key does. The front
//! ends (`main.rs` for the terminal, `gpu` for the window) own the output and
//! feed key events in.

use crate::game::Game;
use crate::input::{Action, Controls, Hold, Input};
use crate::menu::{Command, Menu, MenuKey};
use crate::save::{self, Display, Look, Quality, Settings};
use crate::term::{Charset, ColorMode, TextLayer};
use crate::world::World;
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use std::path::{Path, PathBuf};
use std::time::Instant;

pub struct Options {
    pub new_map: bool,
    pub seed: Option<u64>,
    pub size: i32,
    pub map: PathBuf,
    /// Command-line overrides of the saved settings.
    pub colors: Option<ColorMode>,
    pub charset: Option<Charset>,
    pub display: Option<Display>,
    pub quality: Option<Quality>,
    pub look: Option<Look>,
    pub fps: u32,
    pub snapshot: Option<PathBuf>,
}

impl Options {
    /// Saves and settings live next to the map file.
    fn data_dir(&self) -> PathBuf {
        self.map
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."))
    }
    fn saves_dir(&self) -> PathBuf {
        self.data_dir().join("saves")
    }
    fn settings_path(&self) -> PathBuf {
        self.data_dir().join("settings.txt")
    }
}

pub fn time_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1)
}

/// Generate a city and store it. A failure to save is returned as text: the
/// game can go on without the file.
pub fn generate_and_save(seed: u64, size: i32, path: &Path) -> (World, Option<String>) {
    let w = World::generate(seed, size);
    let err = w.save(path).err();
    (
        w,
        err.map(|e| format!("Could not save the map to {}: {e}", path.display())),
    )
}

fn key_hold(code: KeyCode) -> Option<Hold> {
    Some(match code {
        KeyCode::Up => Hold::Up,
        KeyCode::Down => Hold::Down,
        KeyCode::Left => Hold::Left,
        KeyCode::Right => Hold::Right,
        KeyCode::Char(' ') => Hold::Space,
        _ => return None,
    })
}

fn key_action(code: KeyCode) -> Option<Action> {
    Some(match code {
        KeyCode::Char('e' | 'E') | KeyCode::Enter => Action::EnterExit,
        KeyCode::Char('v' | 'V') | KeyCode::Tab => Action::ToggleView,
        KeyCode::Char('n' | 'N') => Action::ToggleNight,
        KeyCode::Char('r' | 'R') => Action::RotateCamera,
        KeyCode::Char('+' | '=') => Action::ZoomIn,
        KeyCode::Char('-' | '_') => Action::ZoomOut,
        KeyCode::Char('f' | 'F') => Action::Fire,
        KeyCode::Char('w' | 'W') => Action::NextWeapon,
        KeyCode::Char('c' | 'C') => Action::CycleCharset,
        KeyCode::Char(c @ '1'..='9') => Action::Weapon(c as usize - '1' as usize),
        KeyCode::Char('h' | 'H') => Action::Horn,
        KeyCode::Char('q' | 'Q') => Action::Quit,
        _ => return None,
    })
}

fn menu_key(code: KeyCode) -> Option<MenuKey> {
    Some(match code {
        KeyCode::Up => MenuKey::Up,
        KeyCode::Down => MenuKey::Down,
        KeyCode::Left => MenuKey::Left,
        KeyCode::Right => MenuKey::Right,
        KeyCode::Enter | KeyCode::Char(' ') => MenuKey::Enter,
        KeyCode::Esc | KeyCode::Backspace => MenuKey::Back,
        _ => return None,
    })
}

pub struct App {
    pub o: Options,
    pub game: Game,
    pub input: Input,
    pub menu: Menu,
    pub menu_open: bool,
    /// Current choices. The front ends read them every frame.
    pub settings: Settings,
    pub quit: bool,
    start: Instant,
}

impl App {
    pub fn new(o: Options, world: World) -> App {
        let mut settings = Settings::load(&o.settings_path());
        settings.charset = o.charset.unwrap_or(settings.charset);
        settings.colors = o.colors.unwrap_or(settings.colors);
        settings.display = o.display.unwrap_or(settings.display);
        settings.quality = o.quality.unwrap_or(settings.quality);
        settings.look = o.look.unwrap_or(settings.look);
        let seed = world.seed;
        let mut game = Game::new(world, seed ^ time_seed());
        game.view = settings.view;
        let mut app = App {
            o,
            game,
            input: Input::new(false),
            menu: Menu::new(),
            menu_open: false,
            settings,
            quit: false,
            start: Instant::now(),
        };
        app.open_menu();
        app.save_settings();
        app
    }

    /// Seconds since the program started: the clock for held keys.
    pub fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    pub fn save_settings(&self) {
        let _ = self.settings.save(&self.o.settings_path());
    }

    fn open_menu(&mut self) {
        self.menu.open(save::list_slots(&self.o.saves_dir()));
        self.menu_open = true;
    }

    fn close_menu(&mut self) {
        self.menu_open = false;
        self.menu.started = true;
        self.release_keys();
    }

    /// Forget held keys, e.g. when the menu opens or the window loses focus.
    pub fn release_keys(&mut self) {
        self.input = Input::new(self.input.enhanced);
    }

    fn start_game(&mut self, mut game: Game) {
        game.view = self.settings.view;
        self.game = game;
        self.close_menu();
    }

    fn command(&mut self, c: Command) {
        match c {
            Command::None => {}
            Command::Resume => self.close_menu(),
            Command::NewGame { new_city } => {
                let (world, problem) = if new_city {
                    generate_and_save(time_seed(), self.o.size, &self.o.map)
                } else {
                    // A fresh copy of the current city, without any damage.
                    let w = World::from_text(&self.game.world.to_text()).expect("a city's own text always loads");
                    (w, None)
                };
                let seed = world.seed;
                self.start_game(Game::new(world, seed ^ time_seed()));
                if let Some(p) = problem {
                    self.game.say(&p);
                } else if new_city {
                    self.game.say(&format!("Welcome to a new city (seed {seed})!"));
                }
            }
            Command::Load(slot) => match save::read_slot(&self.o.saves_dir(), slot) {
                Ok(g) => {
                    self.start_game(g);
                    self.game.say(&format!("Loaded {}", save::slot_name(slot)));
                }
                Err(e) => self.menu.note = format!("Load failed: {e}"),
            },
            Command::Save(slot) => {
                let dir = self.o.saves_dir();
                self.menu.note = match save::write_slot(&self.game, &dir, slot) {
                    Ok(()) => format!("Saved to {}", save::slot_name(slot)),
                    Err(e) => format!("Save failed: {e}"),
                };
                self.menu.slots = save::list_slots(&dir);
            }
            Command::Settings(s) => {
                self.settings = s;
                self.game.view = s.view;
                self.save_settings();
            }
            Command::Quit => self.quit = true,
        }
    }

    pub fn handle_key(&mut self, code: KeyCode, mods: KeyModifiers, kind: KeyEventKind) {
        let pressed = kind != KeyEventKind::Release;
        if pressed && mods.contains(KeyModifiers::CONTROL) && matches!(code, KeyCode::Char('c' | 'C')) {
            self.quit = true;
            return;
        }
        if self.menu_open {
            if let (true, Some(k)) = (pressed, menu_key(code)) {
                let c = self.menu.key(k, &self.settings, save::now_unix());
                self.command(c);
            }
            return;
        }
        if let Some(h) = key_hold(code) {
            if pressed {
                let now = self.now();
                self.input.press(h, now);
            } else {
                self.input.release(h);
            }
        }
        if kind != KeyEventKind::Press {
            return;
        }
        if code == KeyCode::Esc {
            self.open_menu();
            return;
        }
        if matches!(code, KeyCode::Char('m' | 'M')) {
            self.settings.minimap = !self.settings.minimap;
            self.save_settings();
            return;
        }
        match key_action(code) {
            Some(Action::CycleCharset) if self.settings.display == Display::Terminal => {
                self.settings.charset = self.settings.charset.next();
                self.game.say(&format!("Characters: {}", self.settings.charset.name()));
                self.save_settings();
            }
            // In the window the same key switches the ASCII look.
            Some(Action::CycleCharset) => {
                self.settings.look = self.settings.look.step(1);
                self.game.say(&format!("Look: {}", self.settings.look.name()));
                self.save_settings();
            }
            Some(Action::Quit) => self.quit = true,
            Some(Action::ToggleView) => {
                self.game.action(Action::ToggleView);
                self.settings.view = self.game.view;
                self.save_settings();
            }
            Some(a) => self.game.action(a),
            None => {}
        }
    }

    /// Advance the game unless the menu is open.
    pub fn update(&mut self, dt: f32) {
        self.game.car_damage = self.settings.car_damage;
        if !self.menu_open {
            let c = Controls::read(&self.input, self.now());
            self.game.update(dt, c);
        }
        self.quit |= self.game.quit;
    }

    pub fn status(&self, fps: f32) -> String {
        if self.menu_open {
            " MENU │ ↑↓ choose  Enter select  ←→ change  Esc back".into()
        } else {
            format!("{} │ {:.0} fps", self.game.status(), fps)
        }
    }

    /// The menu on a `cols` x `rows` character grid, if it is open.
    pub fn overlay(&self, cols: usize, rows: usize) -> Option<TextLayer> {
        self.menu_open
            .then(|| self.menu.draw(&self.settings, save::now_unix(), cols, rows))
    }

    pub fn autosave(&self) {
        if self.menu.started {
            let _ = save::write_slot(&self.game, &self.o.saves_dir(), 0);
        }
    }
}
