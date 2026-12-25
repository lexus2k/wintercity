//! Save games and settings. Both are plain text. A save contains the whole
//! city as well, so it loads correctly even after a new city was generated.

use crate::game::{Game, Parked, PlayerCar, View, Wreck};
use crate::math::*;
use crate::scene::{build_static, static_lights};
use crate::term::{Charset, ColorMode};
use crate::world::World;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

const SAVE_MAGIC: &str = "WINTERCITY-SAVE 1";
/// Slot 0 is the autosave written on quit; 1..=SLOTS are manual saves.
pub const SLOTS: usize = 5;

pub fn slot_path(dir: &Path, slot: usize) -> PathBuf {
    if slot == 0 {
        dir.join("autosave.txt")
    } else {
        dir.join(format!("slot{slot}.txt"))
    }
}

pub fn slot_name(slot: usize) -> String {
    if slot == 0 {
        "Autosave".into()
    } else {
        format!("Slot {slot}")
    }
}

/// What the load/save menus show about a slot.
#[derive(Clone, Debug, PartialEq)]
pub struct SaveInfo {
    /// Unix time of saving.
    pub saved: u64,
    pub hour: f32,
    pub in_car: bool,
    pub seed: u64,
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// "just now", "5 min ago", "3 h ago", "2 days ago".
pub fn age(saved: u64, now: u64) -> String {
    let s = now.saturating_sub(saved);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        86_400..=172_799 => "1 day ago".into(),
        _ => format!("{} days ago", s / 86_400),
    }
}

impl SaveInfo {
    pub fn describe(&self, now: u64) -> String {
        let h = self.hour as u32;
        let m = ((self.hour - h as f32) * 60.0) as u32;
        let place = if self.in_car { "driving" } else { "on foot" };
        format!("{h:02}:{m:02} {place}, {}", age(self.saved, now))
    }
}

/// Read only the header of every slot (0..=SLOTS).
pub fn list_slots(dir: &Path) -> Vec<Option<SaveInfo>> {
    (0..=SLOTS)
        .map(|slot| {
            let text = std::fs::read_to_string(slot_path(dir, slot)).ok()?;
            parse_header(&text).ok().map(|(info, _)| info)
        })
        .collect()
}

pub fn write_slot(game: &Game, dir: &Path, slot: usize) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    // Write to a temporary file first so a crash never leaves half a save.
    let path = slot_path(dir, slot);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, to_text(game, now_unix()))?;
    std::fs::rename(tmp, path)
}

pub fn read_slot(dir: &Path, slot: usize) -> Result<Game, String> {
    let path = slot_path(dir, slot);
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    from_text(&text)
}

pub fn to_text(g: &Game, saved: u64) -> String {
    let mut s = String::new();
    let c = &g.car;
    let me = &g.me;
    let _ = writeln!(s, "{SAVE_MAGIC}");
    let _ = writeln!(s, "saved {saved}");
    let _ = writeln!(s, "hour {:.4}", g.hour);
    let _ = writeln!(s, "in_car {}", g.in_car as u8);
    let _ = writeln!(
        s,
        "car {:.3} {:.3} {:.4} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} {:.3}",
        c.pos.x, c.pos.z, c.yaw, c.speed, c.vel.x, c.vel.z, c.hp, c.color.x, c.color.y, c.color.z
    );
    let _ = writeln!(s, "car_respawn {:.3}", g.car_respawn);
    let _ = writeln!(
        s,
        "me {:.3} {:.3} {:.4} {:.3} {}",
        me.pos.x, me.pos.z, me.yaw, me.hp, me.weapon
    );
    let _ = writeln!(s, "iso {} {:.3}", g.iso_rot, g.zoom);
    let _ = write!(s, "wrecks {}", g.wrecks.len());
    for w in &g.wrecks {
        let _ = write!(s, " {:.3} {:.3} {:.4}", w.pos.x, w.pos.z, w.yaw);
    }
    let _ = writeln!(s);
    let broken: Vec<String> = (0..g.world.props.len())
        .filter(|&i| g.world.prop_broken[i])
        .map(|i| i.to_string())
        .collect();
    let _ = writeln!(s, "broken_props {}", broken.join(" "));
    let mut windows: Vec<u64> = g.broken_windows.iter().copied().collect();
    windows.sort_unstable();
    let windows: Vec<String> = windows.iter().map(|w| format!("{w:x}")).collect();
    let _ = writeln!(s, "broken_windows {}", windows.join(" "));
    // Lines added after version 1 of the format: optional, in any order.
    let _ = writeln!(s, "weather {:.1}", g.weather_t);
    let _ = writeln!(s, "wanted {:.3}", g.police.wanted);
    let _ = writeln!(s, "police_car {}", c.police as u8);
    let razed: Vec<String> = (0..g.world.razed.len())
        .filter(|&i| g.world.razed[i])
        .map(|i| i.to_string())
        .collect();
    let _ = writeln!(s, "razed {}", razed.join(" "));
    for p in &g.parked {
        let _ = writeln!(
            s,
            "parked {:.3} {:.3} {:.4} {:.3} {:.3} {:.3} {:.3} {} {}",
            p.pos.x, p.pos.z, p.yaw, p.hp, p.color.x, p.color.y, p.color.z, p.roof_snow as u8, p.police as u8
        );
    }
    let _ = writeln!(s, "world");
    s.push_str(&g.world.to_text());
    s
}

/// Values of a `key v1 v2 ...` line.
fn fields<'a>(line: Option<&'a str>, key: &str) -> Result<Vec<&'a str>, String> {
    let line = line.ok_or_else(|| format!("save ends before '{key}'"))?;
    let mut it = line.split_whitespace();
    if it.next() != Some(key) {
        return Err(format!("expected '{key}', got '{line}'"));
    }
    Ok(it.collect())
}

fn nums(v: &[&str], n: usize, key: &str) -> Result<Vec<f32>, String> {
    if v.len() < n {
        return Err(format!("'{key}' needs {n} values"));
    }
    v.iter()
        .map(|x| x.parse::<f32>().map_err(|e| format!("'{key}': {e}")))
        .collect()
}

/// Parse the header (everything before `world`). Returns the info and the
/// byte offset where the world text starts.
fn parse_header(text: &str) -> Result<(SaveInfo, usize), String> {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some(SAVE_MAGIC) {
        return Err("not a winter-city save".into());
    }
    let saved = fields(lines.next(), "saved")?
        .first()
        .and_then(|v| v.parse().ok())
        .ok_or("bad 'saved'")?;
    let hour = nums(&fields(lines.next(), "hour")?, 1, "hour")?[0];
    let in_car = fields(lines.next(), "in_car")?.first() == Some(&"1");
    let start = text.find("\nworld\n").ok_or("save has no world")? + "\nworld\n".len();
    let seed = text[start..]
        .lines()
        .nth(1)
        .and_then(|l| l.strip_prefix("seed "))
        .and_then(|v| v.trim().parse().ok())
        .unwrap_or(0);
    Ok((
        SaveInfo {
            saved,
            hour,
            in_car,
            seed,
        },
        start,
    ))
}

pub fn from_text(text: &str) -> Result<Game, String> {
    let (info, world_at) = parse_header(text)?;
    let world = World::from_text(&text[world_at..])?;
    let mut lines = text[..world_at].lines().skip(4);
    let car = nums(&fields(lines.next(), "car")?, 10, "car")?;
    let respawn = nums(&fields(lines.next(), "car_respawn")?, 1, "car_respawn")?[0];
    let me = nums(&fields(lines.next(), "me")?, 5, "me")?;
    let iso = nums(&fields(lines.next(), "iso")?, 2, "iso")?;
    let wrecks = fields(lines.next(), "wrecks")?;
    let broken_props = fields(lines.next(), "broken_props")?;
    let broken_windows = fields(lines.next(), "broken_windows")?;
    let mut parked: Option<Vec<Parked>> = None;
    let mut razed: Vec<usize> = Vec::new();
    let (mut weather, mut wanted, mut police_car) = (0.0, 0.0, false);
    for line in lines {
        let v: Vec<&str> = line.split_whitespace().collect();
        match v.first() {
            Some(&"weather") => weather = nums(&v[1..], 1, "weather")?[0],
            Some(&"wanted") => wanted = nums(&v[1..], 1, "wanted")?[0],
            Some(&"razed") => razed = v[1..].iter().filter_map(|i| i.parse().ok()).collect(),
            Some(&"police_car") => {
                police_car = v.get(1) == Some(&"1");
                // Written by a version that knows parked cars, even if none is left.
                parked.get_or_insert_default();
            }
            Some(&"parked") => {
                let n = nums(&v[1..], 9, "parked")?;
                parked.get_or_insert_default().push(Parked {
                    pos: v2(n[0], n[1]),
                    yaw: n[2],
                    hp: n[3],
                    color: v3(n[4], n[5], n[6]),
                    roof_snow: n[7] > 0.5,
                    police: n[8] > 0.5,
                });
            }
            _ => {}
        }
    }

    let mut g = Game::new(world, info.seed ^ info.saved);
    g.hour = info.hour.rem_euclid(24.0);
    g.in_car = info.in_car;
    g.car = PlayerCar {
        pos: v2(car[0], car[1]),
        yaw: car[2],
        speed: car[3],
        vel: v2(car[4], car[5]),
        steer: 0.0,
        hp: car[6],
        color: v3(car[7], car[8], car[9]),
        braking: false,
        police: police_car,
    };
    g.weather_t = weather;
    g.police.wanted = wanted.clamp(0.0, crate::police::MAX_WANTED);
    // Older saves have no parked cars: keep the ones just generated.
    if let Some(p) = parked {
        g.parked = p;
    }
    g.car_respawn = respawn;
    g.me.pos = v2(me[0], me[1]);
    g.me.yaw = me[2];
    g.me.hp = me[3];
    g.me.weapon = (me[4] as usize).min(crate::combat::Weapon::ALL.len() - 1);
    g.iso_rot = (iso[0] as i32).rem_euclid(4);
    g.zoom = iso[1].clamp(8.0, 60.0);
    let n = wrecks.first().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    let w = nums(&wrecks[1..], n * 3, "wrecks")?;
    g.wrecks = (0..n)
        .map(|k| Wreck {
            pos: v2(w[3 * k], w[3 * k + 1]),
            yaw: w[3 * k + 2],
        })
        .collect();
    for b in razed {
        if b < g.world.buildings.len() {
            g.world.set_razed(b, true);
        }
    }
    for p in broken_props {
        let i: usize = p.parse().map_err(|e| format!("broken_props: {e}"))?;
        if i < g.world.props.len() {
            g.world.prop_broken[i] = true;
            g.world.prop_hp[i] = 0.0;
        }
    }
    for w in broken_windows {
        g.broken_windows
            .insert(u64::from_str_radix(w, 16).map_err(|e| format!("broken_windows: {e}"))?);
    }
    // Rebuild the static scene with the damage, and put NPCs around the player.
    let (grid, chunks) = build_static(&g.world);
    g.grid = grid;
    g.chunks = chunks;
    g.lights = static_lights(&g.world);
    g.focus = g.player_pos();
    g.repopulate();
    g.say("Game loaded.");
    Ok(g)
}

/// Where the game is shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Display {
    Terminal,
    /// A window with 3D accelerated graphics (needs the `gpu` feature).
    Window,
}

impl Display {
    pub fn name(self) -> &'static str {
        match self {
            Display::Terminal => "terminal",
            Display::Window => "3D window",
        }
    }
}

/// Level of detail of the 3D window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quality {
    Low,
    Medium,
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Low, Quality::Medium, Quality::High];

    pub fn name(self) -> &'static str {
        match self {
            Quality::Low => "low",
            Quality::Medium => "medium",
            Quality::High => "high",
        }
    }
    pub fn parse(s: &str) -> Option<Quality> {
        Quality::ALL.into_iter().find(|q| q.name() == s)
    }
    /// The level `d` steps away, wrapping around.
    pub fn step(self, d: i32) -> Quality {
        Quality::ALL[(self as i32 + d).rem_euclid(3) as usize]
    }
}

/// Style of the 3D window.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Normal,
    /// Made of characters, drawn by the graphics card.
    Ascii,
    /// The same with tiny characters, for more detail.
    AsciiSmall,
}

impl Look {
    pub const ALL: [Look; 3] = [Look::Normal, Look::Ascii, Look::AsciiSmall];

    pub fn name(self) -> &'static str {
        match self {
            Look::Normal => "normal",
            Look::Ascii => "ascii",
            Look::AsciiSmall => "ascii-small",
        }
    }
    pub fn parse(s: &str) -> Option<Look> {
        Look::ALL.into_iter().find(|l| l.name() == s)
    }
    pub fn step(self, d: i32) -> Look {
        Look::ALL[(self as i32 + d).rem_euclid(3) as usize]
    }
}

/// Rendering choices remembered between runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub display: Display,
    pub quality: Quality,
    pub look: Look,
    pub charset: Charset,
    pub view: View,
    pub colors: ColorMode,
    pub minimap: bool,
    /// The player's own car can be damaged and wrecked.
    pub car_damage: bool,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            // Windows players usually start the game from the file manager.
            display: if cfg!(all(windows, feature = "gpu")) {
                Display::Window
            } else {
                Display::Terminal
            },
            quality: Quality::Medium,
            look: Look::Normal,
            charset: Charset::Ascii,
            view: View::Iso,
            colors: ColorMode::TrueColor,
            minimap: true,
            car_damage: false,
        }
    }
}

pub fn view_name(v: View) -> &'static str {
    match v {
        View::Iso => "isometric",
        View::First => "first person",
    }
}

pub fn colors_name(c: ColorMode) -> &'static str {
    match c {
        ColorMode::TrueColor => "true colour",
        ColorMode::Ansi256 => "256 colours",
    }
}

impl Settings {
    pub fn to_text(self) -> String {
        let view = if self.view == View::Iso { "iso" } else { "first" };
        let colors = if self.colors == ColorMode::TrueColor {
            "true"
        } else {
            "256"
        };
        let display = if self.display == Display::Window {
            "window"
        } else {
            "terminal"
        };
        format!(
            "display {display}\nquality {}\nlook {}\nchars {}\nview {view}\ncolors {colors}\nminimap {}\ncar_damage {}\n",
            self.quality.name(),
            self.look.name(),
            self.charset.name(),
            if self.minimap { "on" } else { "off" },
            if self.car_damage { "on" } else { "off" }
        )
    }

    /// Unknown or broken lines are ignored, so an old file never stops the game.
    pub fn from_text(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let mut it = line.split_whitespace();
            match (it.next(), it.next()) {
                (Some("display"), Some("window")) if cfg!(feature = "gpu") => s.display = Display::Window,
                (Some("display"), Some("terminal")) => s.display = Display::Terminal,
                (Some("quality"), Some(v)) => s.quality = Quality::parse(v).unwrap_or(s.quality),
                (Some("look"), Some(v)) => s.look = Look::parse(v).unwrap_or(s.look),
                (Some("minimap"), Some(v)) => s.minimap = v == "on",
                (Some("car_damage"), Some(v)) => s.car_damage = v == "on",
                (Some("chars"), Some(v)) => s.charset = Charset::parse(v).unwrap_or(s.charset),
                (Some("view"), Some("iso")) => s.view = View::Iso,
                (Some("view"), Some("first")) => s.view = View::First,
                (Some("colors"), Some("true")) => s.colors = ColorMode::TrueColor,
                (Some("colors"), Some("256")) => s.colors = ColorMode::Ansi256,
                _ => {}
            }
        }
        s
    }

    pub fn load(path: &Path) -> Settings {
        std::fs::read_to_string(path)
            .map(|t| Settings::from_text(&t))
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_text())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::{PropKind, DEFAULT_SIZE};

    #[test]
    fn save_and_load_restore_the_game() {
        let mut g = Game::new(World::generate(8, DEFAULT_SIZE), 8);
        g.hour = 21.25;
        g.car.pos = g.car.pos + v2(3.0, 0.0);
        g.car.hp = 7.5;
        g.action(crate::input::Action::EnterExit);
        g.me.weapon = 1;
        g.me.hp = 6.0;
        let lamp = g.world.props.iter().position(|p| p.kind == PropKind::Lamp).unwrap();
        g.world.damage_prop(lamp, 100.0);
        g.broken_windows.insert(0x1234_5678_9abc);
        g.wrecks.push(Wreck {
            pos: v2(50.0, 60.0),
            yaw: 0.5,
        });

        g.parked.truncate(3);
        g.parked[1].hp = 2.5;
        g.police.wanted = 1.5;
        g.weather_t = 77.0;

        let text = to_text(&g, 1_000_000);
        let back = from_text(&text).expect("load");
        assert!((back.hour - 21.25).abs() < 1e-3);
        assert!(!back.in_car);
        assert!((back.car.pos - g.car.pos).len() < 0.01);
        assert!((back.car.hp - 7.5).abs() < 1e-3);
        assert!((back.me.pos - g.me.pos).len() < 0.01);
        assert_eq!(back.me.weapon, 1);
        assert!(back.world.prop_broken[lamp]);
        assert!(back.broken_windows.contains(&0x1234_5678_9abc));
        assert_eq!(back.wrecks.len(), 1);
        assert_eq!(back.parked.len(), 3);
        assert!((back.parked[1].pos - g.parked[1].pos).len() < 0.01 && back.parked[1].hp == 2.5);
        assert_eq!(back.police.stars(), 2);
        assert_eq!(back.weather_t, 77.0);
        // Saves from before parked cars existed still load.
        let old: String = text
            .lines()
            .filter(|l| {
                !["weather ", "wanted ", "police_car ", "parked "]
                    .iter()
                    .any(|k| l.starts_with(k))
            })
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(from_text(&old).expect("old save").parked.len() > 3);
        assert_eq!(back.world.tiles, g.world.tiles);
        assert!(!back.peds.is_empty(), "NPCs are spawned around the player");
        // The broken lamp's light is gone after loading.
        let lp = v2(g.world.props[lamp].x, g.world.props[lamp].z);
        assert!(back.lights.iter().all(|l| (l.light.pos.xz() - lp).len() > 1.5));
    }

    #[test]
    fn slots_on_disk() {
        let dir = std::env::temp_dir().join(format!("winter-city-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let g = Game::new(World::generate(3, 48), 3);
        assert!(list_slots(&dir).iter().all(Option::is_none));
        write_slot(&g, &dir, 2).unwrap();
        let slots = list_slots(&dir);
        assert_eq!(slots.len(), SLOTS + 1);
        assert!(slots[2].is_some() && slots[1].is_none());
        assert_eq!(slots[2].as_ref().unwrap().seed, 3);
        assert!(read_slot(&dir, 2).is_ok());
        assert!(read_slot(&dir, 1).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rejects_bad_saves() {
        assert!(from_text("hello").is_err());
        let g = Game::new(World::generate(3, 48), 3);
        let text = to_text(&g, 5).replace("\nme ", "\nmy ");
        assert!(from_text(&text).is_err());
    }

    #[test]
    fn settings_round_trip_and_default_to_ascii() {
        assert_eq!(Settings::default().charset, Charset::Ascii);
        let s = Settings {
            display: Settings::default().display,
            quality: Quality::High,
            look: Look::AsciiSmall,
            charset: Charset::Shade,
            view: View::First,
            colors: ColorMode::Ansi256,
            minimap: false,
            car_damage: true,
        };
        assert_eq!(Settings::from_text(&s.to_text()), s);
        assert_eq!(Settings::from_text("garbage\nchars nope"), Settings::default());
    }

    #[test]
    fn ages() {
        assert_eq!(age(100, 130), "just now");
        assert_eq!(age(0, 300), "5 min ago");
        assert_eq!(age(0, 7200), "2 h ago");
        assert_eq!(age(0, 3 * 86_400), "3 days ago");
    }
}
