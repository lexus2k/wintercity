//! The 3D window: the same game drawn with the graphics card. `Windows::run`
//! is the counterpart of `run_terminal`; it feeds key events to `App` in the
//! terminal's key format, so both front ends behave the same.

mod draw;
mod models;
mod ui;

use crate::app::App;
use crate::game::Game;
use crate::input::{Action, Input};
use crate::save::{Display, Look, Quality};
use crate::world::World;
use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
use draw::{Gpu, Overlay};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand;
use winit::window::{Fullscreen, Window, WindowId};

/// A short reason that fits into the menu.
fn no_display(e: winit::error::EventLoopError) -> String {
    match e {
        winit::error::EventLoopError::Os(_) => "no display found".into(),
        e => e.to_string(),
    }
}

/// The system's event loop. It can only be created once per process, so it
/// is kept while the player is back in the terminal.
#[derive(Default)]
pub struct Windows {
    events: Option<EventLoop<()>>,
}

impl Windows {
    /// Play in the window until the player quits or switches to the terminal.
    pub fn run(&mut self, app: &mut App) -> Result<(), String> {
        if self.events.is_none() {
            self.events = Some(EventLoop::new().map_err(no_display)?);
        }
        let events = self.events.as_mut().expect("created above");
        app.input = Input::new(true);
        let mut front = Front {
            app,
            open: None,
            error: None,
            mods: ModifiersState::empty(),
            last: Instant::now(),
            fps: 60.0,
            wheel: 0.0,
        };
        events.run_app_on_demand(&mut front).map_err(|e| e.to_string())?;
        front.error.map_or(Ok(()), Err)
    }
}

struct Front<'a> {
    app: &'a mut App,
    open: Option<(Arc<Window>, Gpu)>,
    error: Option<String>,
    mods: ModifiersState,
    last: Instant,
    fps: f32,
    wheel: f32,
}

/// The terminal's name for a key. Letters go by their position on a Latin
/// keyboard, so shortcuts also work with e.g. a Russian layout.
fn key_code(event: &winit::event::KeyEvent) -> Option<KeyCode> {
    use winit::keyboard::KeyCode as P;
    Some(match &event.logical_key {
        Key::Named(NamedKey::ArrowUp) => KeyCode::Up,
        Key::Named(NamedKey::ArrowDown) => KeyCode::Down,
        Key::Named(NamedKey::ArrowLeft) => KeyCode::Left,
        Key::Named(NamedKey::ArrowRight) => KeyCode::Right,
        Key::Named(NamedKey::Enter) => KeyCode::Enter,
        Key::Named(NamedKey::Escape) => KeyCode::Esc,
        Key::Named(NamedKey::Backspace) => KeyCode::Backspace,
        Key::Named(NamedKey::Tab) => KeyCode::Tab,
        Key::Named(NamedKey::Space) => KeyCode::Char(' '),
        Key::Character(s) => {
            let c = s.chars().next()?;
            if c.is_ascii() {
                return Some(KeyCode::Char(c));
            }
            let PhysicalKey::Code(p) = event.physical_key else {
                return None;
            };
            KeyCode::Char(match p {
                P::KeyC => 'c',
                P::KeyE => 'e',
                P::KeyF => 'f',
                P::KeyH => 'h',
                P::KeyM => 'm',
                P::KeyN => 'n',
                P::KeyQ => 'q',
                P::KeyR => 'r',
                P::KeyV => 'v',
                P::KeyW => 'w',
                _ => return None,
            })
        }
        _ => return None,
    })
}

impl Front<'_> {
    fn create(&mut self, el: &ActiveEventLoop) -> Result<(Arc<Window>, Gpu), String> {
        let window = Arc::new(
            el.create_window(
                Window::default_attributes()
                    .with_title("Winter City")
                    .with_inner_size(winit::dpi::LogicalSize::new(1280, 720))
                    .with_min_inner_size(winit::dpi::LogicalSize::new(640, 360)),
            )
            .map_err(|e| e.to_string())?,
        );
        let size = window.inner_size();
        let gpu = Gpu::new(
            Some(window.clone()),
            (size.width.max(1), size.height.max(1)),
            self.app.settings.quality,
            self.app.settings.look,
        )?;
        window.set_title(&format!("Winter City - {}", gpu.name));
        Ok((window, gpu))
    }

    fn redraw(&mut self, el: &ActiveEventLoop) {
        let dt = self.last.elapsed().as_secs_f32();
        self.last = Instant::now();
        self.fps += (1.0 / dt.max(1e-4) - self.fps) * 0.05;
        self.app.update(dt.min(0.1));
        if self.app.quit || self.app.settings.display != Display::Window {
            el.exit();
            return;
        }
        let status = self.app.status(self.fps);
        let Some((_, gpu)) = &mut self.open else { return };
        gpu.set_style(self.app.settings.quality, self.app.settings.look);
        let grid = gpu.grid();
        let menu = self.app.overlay(grid.cols, grid.rows);
        let over = Overlay {
            status: &status,
            menu: menu.as_ref(),
            minimap: self.app.settings.minimap,
        };
        if !gpu.present(&self.app.game, &over) {
            // Minimised or being resized: don't spin.
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

impl ApplicationHandler for Front<'_> {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.open.is_none() {
            match self.create(el) {
                Ok(w) => self.open = Some(w),
                Err(e) => {
                    self.error = Some(e);
                    el.exit();
                }
            }
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.app.quit = true;
                el.exit();
            }
            WindowEvent::Resized(s) => {
                if let Some((_, gpu)) = &mut self.open {
                    gpu.resize((s.width, s.height));
                }
            }
            WindowEvent::RedrawRequested => self.redraw(el),
            WindowEvent::Focused(false) => self.app.release_keys(),
            WindowEvent::ModifiersChanged(m) => self.mods = m.state(),
            WindowEvent::MouseWheel { delta, .. } if !self.app.menu_open => {
                self.wheel += match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 60.0,
                };
                while self.wheel.abs() >= 1.0 {
                    let up = self.wheel > 0.0;
                    self.app.game.action(if up { Action::ZoomIn } else { Action::ZoomOut });
                    self.wheel -= self.wheel.signum();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state == ElementState::Pressed;
                if event.logical_key == Key::Named(NamedKey::F11) {
                    if let (true, false, Some((w, _))) = (pressed, event.repeat, &self.open) {
                        let full = w.fullscreen().is_none().then_some(Fullscreen::Borderless(None));
                        w.set_fullscreen(full);
                    }
                    return;
                }
                let kind = match (pressed, event.repeat) {
                    (false, _) => KeyEventKind::Release,
                    (true, true) => KeyEventKind::Repeat,
                    (true, false) => KeyEventKind::Press,
                };
                let mods = if self.mods.control_key() {
                    KeyModifiers::CONTROL
                } else {
                    KeyModifiers::NONE
                };
                if let Some(code) = key_code(&event) {
                    self.app.handle_key(code, mods, kind);
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _: &ActiveEventLoop) {
        if let Some((w, _)) = &self.open {
            w.request_redraw();
        }
    }
}

/// Render the test scenes with the graphics card (development aid).
pub fn snapshots(world: World, dir: &Path, quality: Quality, look: Look) -> Result<(), String> {
    let (w, h) = (1280, 720);
    let mut gpu = Gpu::new(None, (w, h), quality, look)?;
    eprintln!("GPU: {}", gpu.name);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    crate::game::scenes(world, &mut |g: &mut Game, name: &str| {
        let status = g.status();
        let t = Instant::now();
        let over = Overlay {
            status: &status,
            menu: None,
            minimap: true,
        };
        let rgb = gpu.capture(g, &over).map_err(std::io::Error::other)?;
        eprintln!("{name}: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
        if name == "signals_fp" {
            // A demanding view: compare the quality levels.
            for q in Quality::ALL {
                gpu.set_style(q, look);
                gpu.bench(g, &over, 5).map_err(std::io::Error::other)?;
                let (cpu, all) = gpu.bench(g, &over, 100).map_err(std::io::Error::other)?;
                eprintln!(
                    "  {} quality: {all:.1} ms per frame, {cpu:.1} of it processor",
                    q.name()
                );
            }
            gpu.set_style(quality, look);
        }
        let mut data = format!("P6\n{w} {h}\n255\n").into_bytes();
        data.extend_from_slice(&rgb);
        std::fs::write(dir.join(format!("{name}.ppm")), data)
    })
    .map_err(|e| e.to_string())
}
