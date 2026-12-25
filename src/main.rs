//! Winter City: drive and walk around a snowy, procedurally generated city,
//! rendered as characters in the terminal or in a 3D accelerated window.

mod app;
mod combat;
mod game;
#[cfg(feature = "gpu")]
mod gpu;
mod input;
mod math;
mod menu;
mod minimap;
mod peds;
mod police;
mod render;
mod save;
mod scene;
mod term;
mod terrain;
mod tracks;
mod traffic;
mod world;

use app::{generate_and_save, time_seed, App, Options};
use crossterm::event::{
    self, Event, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::{cursor, execute, terminal};
use input::Input;
use render::Renderer;
use save::{Display, Look, Quality};
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use term::{Charset, ColorMode, Term};
use world::World;

const USAGE: &str = "\
winter-city - drive and walk through a snowy city, in the terminal or in 3D

USAGE: winter-city [OPTIONS]

OPTIONS:
  --window, --3d  play in a window with 3D accelerated graphics
  --terminal      play in the terminal
                  (the choice is remembered; also in the menu under Rendering)
  --quality Q     detail in the window: low, medium or high
  --look L        style of the window: normal, ascii or ascii-small
  --new           generate a new city even if one is saved
  --seed N        seed for the new city (implies --new)
  --size N        map size in tiles when generating (default 160, min 32)
  --map PATH      map file (default: winter-city/world.txt in the user's data
                  folder); saves and settings are kept next to it
  --256           use 256 colours instead of true colour
  --chars MODE    how pixels become characters: ascii (default), shade,
                  blocks or mono (no colours); also in the menu and with C
  --fps N         terminal frame rate cap (default 30)
  -h, --help      show this help

On first start a city is generated and saved; later starts load it.
Esc opens the menu (new game, load, save, rendering). Q quits and autosaves.
";

fn default_map_path() -> PathBuf {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = var("XDG_DATA_HOME")
        .or_else(|| if cfg!(windows) { var("LOCALAPPDATA") } else { None })
        .or_else(|| var("HOME").map(|h| h.join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("winter-city").join("world.txt")
}

fn parse_args() -> Result<Options, String> {
    let mut o = Options {
        new_map: false,
        seed: None,
        size: world::DEFAULT_SIZE,
        map: default_map_path(),
        colors: None,
        charset: None,
        display: None,
        quality: None,
        look: None,
        fps: 30,
        snapshot: None,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match a.as_str() {
            "--window" | "--3d" => {
                if !cfg!(feature = "gpu") {
                    return Err("this build has no 3D window (it was built without the 'gpu' feature)".into());
                }
                o.display = Some(Display::Window);
            }
            "--terminal" => o.display = Some(Display::Terminal),
            "--quality" => {
                let v = value("--quality")?;
                o.quality = Some(Quality::parse(&v).ok_or(format!("--quality: unknown level '{v}'"))?);
            }
            "--look" => {
                let v = value("--look")?;
                o.look = Some(Look::parse(&v).ok_or(format!("--look: unknown look '{v}'"))?);
            }
            "--new" => o.new_map = true,
            "--seed" => {
                o.seed = Some(value("--seed")?.parse().map_err(|e| format!("--seed: {e}"))?);
                o.new_map = true;
            }
            "--size" => o.size = value("--size")?.parse().map_err(|e| format!("--size: {e}"))?,
            "--map" => o.map = PathBuf::from(value("--map")?),
            "--256" => o.colors = Some(ColorMode::Ansi256),
            "--chars" => {
                let v = value("--chars")?;
                o.charset = Some(Charset::parse(&v).ok_or(format!("--chars: unknown charset '{v}'"))?);
            }
            "--fps" => {
                o.fps = value("--fps")?
                    .parse::<u32>()
                    .map_err(|e| format!("--fps: {e}"))?
                    .clamp(5, 120)
            }
            // Development aid: render a few scenes to image files and exit
            // (with --window: using the GPU renderer).
            "--snapshot" => o.snapshot = Some(PathBuf::from(value("--snapshot")?)),
            "-h" | "--help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            _ => return Err(format!("unknown option '{a}'\n\n{USAGE}")),
        }
    }
    Ok(o)
}

fn load_or_generate(o: &Options) -> World {
    if !o.new_map && o.map.exists() {
        match World::load(&o.map) {
            Ok(w) => {
                println!("Loaded city from {}", o.map.display());
                return w;
            }
            Err(e) => eprintln!("Could not load {}: {e}. Generating a new city.", o.map.display()),
        }
    }
    let seed = o.seed.unwrap_or_else(time_seed);
    println!("Generating a new winter city (seed {seed})...");
    let (w, problem) = generate_and_save(seed, o.size, &o.map);
    match problem {
        Some(p) => eprintln!("{p}"),
        None => println!("Saved to {}", o.map.display()),
    }
    w
}

fn restore_terminal(enhanced: bool) {
    let mut out = io::stdout();
    if enhanced {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    let _ = write!(out, "\x1b[0m");
    let _ = execute!(out, cursor::Show, terminal::LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
}

fn draw(app: &App, term: &mut Term, renderer: &mut Renderer, fps: f32) -> io::Result<()> {
    if renderer.w < 20 || renderer.h < 8 {
        let mut out = io::stdout();
        write!(out, "\x1b[0m\x1b[H\x1b[2JTerminal too small")?;
        return out.flush();
    }
    if term.charset() != app.settings.charset {
        term.set_charset(app.settings.charset);
    }
    if term.color_mode() != app.settings.colors {
        term.set_color_mode(app.settings.colors);
    }
    app.game.render(renderer);
    if app.menu_open {
        for p in renderer.out.iter_mut() {
            *p = p.map(|c| (c as u16 * 2 / 5) as u8);
        }
    }
    let rows = term.rows.saturating_sub(1);
    let layer = app.overlay(term.cols, rows).or_else(|| {
        let mono = app.settings.charset == Charset::Mono;
        app.settings
            .minimap
            .then(|| minimap::text(&app.game, term.cols, rows, mono))?
    });
    term.present(
        &renderer.out,
        &renderer.tex,
        renderer.w,
        &app.status(fps),
        layer.as_ref(),
    )
}

/// Play in the terminal until the player quits or switches to the window.
fn run_terminal(app: &mut App) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    execute!(io::stdout(), terminal::EnterAlternateScreen, cursor::Hide)?;
    let enhanced = matches!(terminal::supports_keyboard_enhancement(), Ok(true));
    if enhanced {
        execute!(
            io::stdout(),
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
            )
        )?;
    }
    let default_hook = std::sync::Arc::new(std::panic::take_hook());
    let hook = default_hook.clone();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal(enhanced);
        hook(info);
    }));
    // The Windows console always reports key releases.
    app.input = Input::new(enhanced || cfg!(windows));

    let (cols, rows) = terminal::size()?;
    let mut term = Term::new(cols as usize, rows as usize, app.settings.colors, app.settings.charset);
    let (pw, ph) = term.pixel_size();
    let mut renderer = Renderer::new(pw, ph);
    let mut last = Instant::now();
    let frame_time = Duration::from_secs_f64(1.0 / app.o.fps as f64);
    let mut fps_avg = app.o.fps as f32;

    let result = (|| -> io::Result<()> {
        while !app.quit && app.settings.display == Display::Terminal {
            let frame_start = Instant::now();
            while event::poll(Duration::ZERO)? {
                match event::read()? {
                    Event::Key(k) => app.handle_key(k.code, k.modifiers, k.kind),
                    Event::Resize(c, r) => {
                        term.resize(c as usize, r as usize);
                        let (pw, ph) = term.pixel_size();
                        renderer.resize(pw, ph);
                    }
                    _ => {}
                }
            }
            let dt = last.elapsed().as_secs_f32().min(0.1);
            last = Instant::now();
            app.update(dt);
            draw(app, &mut term, &mut renderer, fps_avg)?;
            let spent = frame_start.elapsed();
            if spent < frame_time {
                std::thread::sleep(frame_time - spent);
            }
            let fps = 1.0 / frame_start.elapsed().as_secs_f32().max(1e-4);
            fps_avg = fps_avg * 0.95 + fps * 0.05;
        }
        Ok(())
    })();
    restore_terminal(enhanced);
    let _ = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| default_hook(info)));
    result
}

/// Run whichever front end is selected; the menu can switch between them.
fn run(o: Options, world: World) -> io::Result<()> {
    let mut app = App::new(o, world);
    #[cfg(feature = "gpu")]
    let mut windows = gpu::Windows::default();
    while !app.quit {
        match app.settings.display {
            Display::Terminal => run_terminal(&mut app)?,
            #[cfg(feature = "gpu")]
            Display::Window => {
                if let Err(e) = windows.run(&mut app) {
                    // Play on in the terminal and say why.
                    eprintln!("3D window: {e}");
                    app.settings.display = Display::Terminal;
                    app.menu.note = format!("No 3D window: {e}");
                }
            }
            #[cfg(not(feature = "gpu"))]
            Display::Window => app.settings.display = Display::Terminal,
        }
    }
    app.autosave();
    Ok(())
}

fn main() {
    let o = match parse_args() {
        Ok(o) => o,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let world = load_or_generate(&o);
    let result = match &o.snapshot {
        #[cfg(feature = "gpu")]
        Some(dir) if o.display == Some(Display::Window) => gpu::snapshots(
            world,
            dir,
            o.quality.unwrap_or(Quality::High),
            o.look.unwrap_or(Look::Normal),
        )
        .map_err(|e| e.to_string()),
        Some(dir) => game::snapshots(world, dir).map_err(|e| e.to_string()),
        None => run(o, world).map_err(|e| e.to_string()),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
