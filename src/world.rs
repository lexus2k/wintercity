//! The city map: procedural generation, saving/loading, and the spatial
//! queries used for collisions, traffic lanes and pedestrian paths.

use crate::math::*;
use crate::terrain::Terrain;
use std::fmt::Write as _;
use std::path::Path;

/// Size of one map tile in metres. A road is two tiles (two lanes) wide.
pub const TILE: f32 = 4.0;
pub const DEFAULT_SIZE: i32 = 160;
/// Height of the heap a collapsed building leaves.
pub const RUBBLE: f32 = 1.7;
/// Decoration (forest) is placed up to this far outside the map.
pub const MARGIN: f32 = 60.0;

const FILE_MAGIC: &str = "WINTERCITY 3";
/// Maps from before the sea coast: the same format without sand.
const FILE_MAGIC_V2: &str = "WINTERCITY 2";
/// Maps from before seasons existed: loaded as an all-winter city.
const FILE_MAGIC_V1: &str = "WINTERCITY 1";
/// The season grid reaches this many tiles beyond the map (the forest margin).
pub const SEASON_PAD: i32 = (MARGIN / TILE) as i32 + 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Season {
    Winter,
    Spring,
    Summer,
    Autumn,
}

impl Season {
    pub const ALL: [Season; 4] = [Season::Winter, Season::Spring, Season::Summer, Season::Autumn];

    pub fn name(self) -> &'static str {
        match self {
            Season::Winter => "Winter",
            Season::Spring => "Spring",
            Season::Summer => "Summer",
            Season::Autumn => "Autumn",
        }
    }
    fn ch(self) -> char {
        match self {
            Season::Winter => 'w',
            Season::Spring => 's',
            Season::Summer => 'u',
            Season::Autumn => 'a',
        }
    }
    fn from_ch(c: char) -> Option<Season> {
        Season::ALL.into_iter().find(|s| s.ch() == c)
    }
}

/// A part of the city with its own season. Every point belongs to the
/// nearest district centre, measured through a noisy warp so borders wander.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct District {
    pub x: f32,
    pub z: f32,
    pub season: Season,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tile {
    /// Open ground: snow, grass or fallen leaves depending on the season.
    Ground,
    /// Road running east-west.
    RoadH,
    /// Road running north-south.
    RoadV,
    /// Intersection.
    Cross,
    /// Zebra crossing on an east-west road.
    CrossH,
    /// Zebra crossing on a north-south road.
    CrossV,
    Sidewalk,
    Building,
    Plaza,
    /// Farm field with crop rows.
    Field,
    /// Forest floor (the trees are props).
    Forest,
    /// Sea, river or pond; frozen in winter. Blocks cars and people.
    Water,
    /// Beach.
    Sand,
}

impl Tile {
    fn ch(self) -> char {
        match self {
            Tile::Ground => '.',
            Tile::RoadH => '=',
            Tile::RoadV => '|',
            Tile::Cross => '+',
            Tile::CrossH => 'h',
            Tile::CrossV => 'v',
            Tile::Sidewalk => ':',
            Tile::Building => '#',
            Tile::Plaza => 'p',
            Tile::Field => ',',
            Tile::Forest => 'f',
            Tile::Water => '~',
            Tile::Sand => 's',
        }
    }
    fn from_ch(c: char) -> Option<Tile> {
        Some(match c {
            '.' => Tile::Ground,
            '=' => Tile::RoadH,
            '|' => Tile::RoadV,
            '+' => Tile::Cross,
            'h' => Tile::CrossH,
            'v' => Tile::CrossV,
            ':' => Tile::Sidewalk,
            '#' => Tile::Building,
            'p' => Tile::Plaza,
            ',' => Tile::Field,
            'f' => Tile::Forest,
            '~' => Tile::Water,
            's' => Tile::Sand,
            _ => return None,
        })
    }
    pub fn is_road(self) -> bool {
        matches!(
            self,
            Tile::RoadH | Tile::RoadV | Tile::Cross | Tile::CrossH | Tile::CrossV
        )
    }
    pub fn ped_ok(self) -> bool {
        matches!(
            self,
            Tile::Ground
                | Tile::Sidewalk
                | Tile::Plaza
                | Tile::CrossH
                | Tile::CrossV
                | Tile::Field
                | Tile::Forest
                | Tile::Sand
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Building {
    /// Tile rectangle, `x1`/`z1` exclusive.
    pub x0: i32,
    pub z0: i32,
    pub x1: i32,
    pub z1: i32,
    pub height: f32,
    pub color: V3,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PropKind {
    /// Pine (green all year, snow on top in winter).
    Tree,
    /// Leafy tree: bare in winter, blossom in spring, orange in autumn.
    Oak,
    Bush,
    Lamp,
    Snowman,
    Bench,
    XmasTree,
    /// Traffic light post. Follows from the road layout, so it is not saved.
    Signal,
}

/// What a traffic light shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Green,
    Yellow,
    Red,
}

/// An intersection with traffic lights; (x, z) is its north-west tile.
#[derive(Clone, Copy, Debug)]
pub struct Signal {
    pub x: i32,
    pub z: i32,
    offset: f32,
}

impl Signal {
    /// Light for traffic running east-west (`along_x`) or north-south.
    pub fn phase(&self, along_x: bool, t: f32) -> Phase {
        const HALF: f32 = 12.0;
        let c = (t + self.offset).rem_euclid(2.0 * HALF);
        let c = if along_x { c } else { (c + HALF) % (2.0 * HALF) };
        match c {
            c if c < 9.0 => Phase::Green,
            c if c < 11.0 => Phase::Yellow,
            _ => Phase::Red,
        }
    }
}

impl PropKind {
    fn ch(self) -> char {
        match self {
            PropKind::Tree => 'T',
            PropKind::Oak => 'O',
            PropKind::Bush => 'U',
            PropKind::Lamp => 'L',
            PropKind::Snowman => 'S',
            PropKind::Bench => 'B',
            PropKind::XmasTree => 'X',
            PropKind::Signal => '?',
        }
    }
    fn from_ch(c: char) -> Option<PropKind> {
        Some(match c {
            'T' => PropKind::Tree,
            'O' => PropKind::Oak,
            'U' => PropKind::Bush,
            'L' => PropKind::Lamp,
            'S' => PropKind::Snowman,
            'B' => PropKind::Bench,
            'X' => PropKind::XmasTree,
            _ => return None,
        })
    }
    /// Collision radius in metres.
    pub fn radius(self) -> f32 {
        match self {
            PropKind::Tree => 0.7,
            PropKind::Oak => 0.6,
            PropKind::Bush => 0.6,
            PropKind::Lamp => 0.2,
            PropKind::Snowman => 0.55,
            PropKind::Bench => 0.8,
            PropKind::XmasTree => 3.8,
            PropKind::Signal => 0.15,
        }
    }
    /// Height in metres, used when projectiles fly over props.
    pub fn height(self) -> f32 {
        match self {
            PropKind::Tree => 6.0,
            PropKind::Oak => 7.0,
            PropKind::Bush => 1.2,
            PropKind::Lamp => 5.6,
            PropKind::Snowman => 2.0,
            PropKind::Bench => 1.0,
            PropKind::XmasTree => 15.0,
            PropKind::Signal => 3.6,
        }
    }
    /// Hit points, or `None` for props that cannot be destroyed.
    pub fn max_hp(self) -> Option<f32> {
        match self {
            PropKind::Lamp | PropKind::Signal => Some(4.0),
            PropKind::Snowman => Some(2.0),
            PropKind::Bench => Some(4.0),
            PropKind::Bush => Some(2.0),
            PropKind::Tree | PropKind::Oak | PropKind::XmasTree => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Prop {
    pub kind: PropKind,
    /// Position in metres.
    pub x: f32,
    pub z: f32,
    /// Orientation; for lamps the direction the arm points (towards the road).
    pub rot: f32,
}

/// Heading indices used by traffic: east, south, west, north.
pub const DIRS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

pub fn dir_yaw(d: usize) -> f32 {
    d as f32 * std::f32::consts::FRAC_PI_2
}

#[derive(Clone, Copy, Debug)]
enum Zone {
    Xmas,
    /// Town centre; the value (0..1) makes buildings taller towards the middle.
    City(f32),
    Suburb,
    Country,
}

pub struct World {
    pub seed: u64,
    pub w: i32,
    pub h: i32,
    pub tiles: Vec<Tile>,
    /// Building index + 1 for each tile, 0 when there is none.
    pub bld: Vec<u16>,
    /// West column of every north-south road.
    pub vroads: Vec<i32>,
    /// North row of every east-west road.
    pub hroads: Vec<i32>,
    vcol: Vec<bool>,
    hrow: Vec<bool>,
    pub buildings: Vec<Building>,
    pub props: Vec<Prop>,
    pub districts: Vec<District>,
    pub signals: Vec<Signal>,
    /// (prop, signal) of every traffic light post.
    pub signal_posts: Vec<(usize, usize)>,
    /// Signal index + 1 of the tiles of an intersection, else 0.
    signal_at: Vec<u16>,
    /// Highest roof or hilltop.
    pub skyline: f32,
    pub terrain: Terrain,
    /// Season of every tile, including `SEASON_PAD` tiles around the map.
    seasons: Vec<Season>,
    prop_grid: Vec<Vec<u32>>,
    ped_block: Vec<bool>,
    /// Buildings that were shot to rubble (not saved with the map).
    pub razed: Vec<bool>,
    /// Runtime damage state of each prop (not saved with the map).
    pub prop_broken: Vec<bool>,
    pub prop_hp: Vec<f32>,
}

/// Shape of the sea coast, from the seed alone.
struct Coast {
    /// Side of the map the sea is on: like `DIRS`.
    side: usize,
    /// Neighbouring side that has a few bays as well.
    second: usize,
    size: i32,
    shift: f32,
}

impl Coast {
    fn new(seed: u64, size: i32) -> Coast {
        let mut rng = Rng::new(seed ^ 0x5EA);
        let side = rng.range(0, 4) as usize;
        Coast {
            side,
            second: (side + if rng.chance(0.5) { 1 } else { 3 }) % 4,
            size,
            shift: rng.rangef(0.0, 500.0),
        }
    }

    /// Tiles from a side of the map, and the position along it.
    fn frame(&self, side: usize, i: i32, j: i32) -> (f32, f32) {
        let (i, j, n) = (i as f32, j as f32, (self.size - 1) as f32);
        match side {
            0 => (n - i, j),
            1 => (n - j, i),
            2 => (i, j),
            _ => (j, i),
        }
    }

    /// How far inside the sea a tile is, in tiles (negative on land).
    fn reach(&self, i: i32, j: i32) -> f32 {
        // Bays and headlands, in proportion to the map.
        let k = self.size as f32 / 160.0;
        let bays = |along: f32, s: f32| {
            noise2(along / 26.0 + self.shift, s) * 0.75 + noise2(along / 8.0, s + self.shift) * 0.25
        };
        let (out, along) = self.frame(self.side, i, j);
        let main = (7.0 + 20.0 * bays(along, 1.5)) * k - out;
        let (out, along) = self.frame(self.second, i, j);
        let bay = (bays(along, 9.5) - 0.5) * 55.0 * k - out;
        main.max(bay)
    }

    /// Close enough to the coast for roads to be affected at all.
    fn near(&self, i: i32, j: i32) -> bool {
        self.frame(self.side, i, j).0.min(self.frame(self.second, i, j).0) < self.size as f32 * 0.36
    }
}

impl World {
    fn empty(seed: u64, w: i32, h: i32) -> World {
        World {
            seed,
            w,
            h,
            tiles: vec![Tile::Ground; (w * h) as usize],
            bld: Vec::new(),
            vroads: Vec::new(),
            hroads: Vec::new(),
            vcol: Vec::new(),
            hrow: Vec::new(),
            buildings: Vec::new(),
            props: Vec::new(),
            districts: vec![District {
                x: w as f32 * TILE * 0.5,
                z: h as f32 * TILE * 0.5,
                season: Season::Winter,
            }],
            signals: Vec::new(),
            signal_posts: Vec::new(),
            signal_at: Vec::new(),
            skyline: 0.0,
            terrain: Terrain::default(),
            seasons: Vec::new(),
            prop_grid: Vec::new(),
            ped_block: Vec::new(),
            razed: Vec::new(),
            prop_broken: Vec::new(),
            prop_hp: Vec::new(),
        }
    }

    pub fn in_bounds(&self, i: i32, j: i32) -> bool {
        i >= 0 && j >= 0 && i < self.w && j < self.h
    }

    fn idx(&self, i: i32, j: i32) -> usize {
        (j * self.w + i) as usize
    }

    /// Tile at tile coordinates. Outside the map, water and beaches at the
    /// edge go on; everything else is open ground.
    pub fn tile(&self, i: i32, j: i32) -> Tile {
        if self.in_bounds(i, j) {
            return self.tiles[self.idx(i, j)];
        }
        match self.tiles[self.idx(i.clamp(0, self.w - 1), j.clamp(0, self.h - 1))] {
            t @ (Tile::Water | Tile::Sand) => t,
            _ => Tile::Ground,
        }
    }

    /// Season at a point in metres (by tile; the shader adds a finer wobble).
    pub fn season_at(&self, x: f32, z: f32) -> Season {
        if self.seasons.is_empty() {
            return Season::Winter;
        }
        let pw = self.w + 2 * SEASON_PAD;
        let ph = self.h + 2 * SEASON_PAD;
        let i = ((x / TILE).floor() as i32 + SEASON_PAD).clamp(0, pw - 1);
        let j = ((z / TILE).floor() as i32 + SEASON_PAD).clamp(0, ph - 1);
        self.seasons[(j * pw + i) as usize]
    }

    /// The season grid (including `SEASON_PAD` tiles around the map) with its
    /// width and height.
    #[cfg_attr(not(feature = "gpu"), allow(dead_code))]
    pub fn season_map(&self) -> (&[Season], usize, usize) {
        let pad = 2 * SEASON_PAD;
        (&self.seasons, (self.w + pad) as usize, (self.h + pad) as usize)
    }

    /// Nearest district through a large-scale noise warp, so borders meander.
    fn compute_season(&self, x: f32, z: f32) -> Season {
        let s = (self.seed % 1000) as f32 * 3.7;
        let wx = x + (noise2(x * 0.012 + s, z * 0.012) - 0.5) * 70.0 + (noise2(x * 0.05, z * 0.05 + s) - 0.5) * 16.0;
        let wz =
            z + (noise2(x * 0.012, z * 0.012 + s + 9.0) - 0.5) * 70.0 + (noise2(x * 0.05 + s, z * 0.05) - 0.5) * 16.0;
        self.districts
            .iter()
            .min_by(|a, b| {
                let da = (a.x - wx).powi(2) + (a.z - wz).powi(2);
                let db = (b.x - wx).powi(2) + (b.z - wz).powi(2);
                da.total_cmp(&db)
            })
            .map_or(Season::Winter, |d| d.season)
    }

    fn compute_seasons(&mut self) {
        let pw = self.w + 2 * SEASON_PAD;
        let ph = self.h + 2 * SEASON_PAD;
        let mut v = Vec::with_capacity((pw * ph) as usize);
        for j in 0..ph {
            for i in 0..pw {
                let x = (i - SEASON_PAD) as f32 * TILE + TILE * 0.5;
                let z = (j - SEASON_PAD) as f32 * TILE + TILE * 0.5;
                v.push(self.compute_season(x, z));
            }
        }
        self.seasons = v;
    }

    fn set(&mut self, i: i32, j: i32, t: Tile) {
        if self.in_bounds(i, j) {
            let k = self.idx(i, j);
            self.tiles[k] = t;
        }
    }

    pub fn size_m(&self) -> V2 {
        v2(self.w as f32 * TILE, self.h as f32 * TILE)
    }

    pub fn building_at(&self, i: i32, j: i32) -> Option<usize> {
        if !self.in_bounds(i, j) {
            return None;
        }
        match self.bld[self.idx(i, j)] {
            0 => None,
            b => Some(b as usize - 1),
        }
    }

    /// Which of a road's two rows/columns this tile is in (0 = north/west).
    pub fn road_sub(&self, i: i32, j: i32) -> (u8, u8) {
        let sx = if i >= 0 && (i as usize) < self.vcol.len() && self.vcol[i as usize] {
            0
        } else {
            1
        };
        let sz = if j >= 0 && (j as usize) < self.hrow.len() && self.hrow[j as usize] {
            0
        } else {
            1
        };
        (sx, sz)
    }

    /// True when a car heading `dir` on tile (i, j) is in the correct
    /// (right-hand) lane of a road running in that direction.
    pub fn lane_ok(&self, i: i32, j: i32, dir: usize) -> bool {
        if !self.in_bounds(i, j) || !self.tile(i, j).is_road() {
            return false;
        }
        let hrow = |z: i32| z >= 0 && self.hrow[z as usize];
        let vcol = |x: i32| x >= 0 && self.vcol[x as usize];
        match dir {
            0 => hrow(j - 1),
            1 => vcol(i),
            2 => hrow(j),
            _ => vcol(i - 1),
        }
    }

    pub fn ped_walkable(&self, i: i32, j: i32) -> bool {
        self.in_bounds(i, j) && self.tile(i, j).ped_ok() && !self.ped_block[self.idx(i, j)]
    }

    /// Does a circle at (x, z) with radius r hit a building, a prop or the
    /// edge of the map?
    pub fn circle_blocked(&self, x: f32, z: f32, r: f32) -> bool {
        let size = self.size_m();
        if x - r < 0.0 || z - r < 0.0 || x + r > size.x || z + r > size.z {
            return true;
        }
        self.circle_hits_tile(x, z, r, |t| t == Tile::Building || t == Tile::Water) || self.prop_hit(x, z, r).is_some()
    }

    /// How far from the shore a point in the water is, metres (up to 8);
    /// 0 on land.
    pub fn water_depth(&self, p: V2) -> f32 {
        let (i, j) = ((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32);
        if self.tile(i, j) != Tile::Water {
            return 0.0;
        }
        let mut d = 8.0f32;
        for b in j - 2..=j + 2 {
            for a in i - 2..=i + 2 {
                if self.tile(a, b) != Tile::Water {
                    let cx = clamp(p.x, a as f32 * TILE, (a + 1) as f32 * TILE);
                    let cz = clamp(p.z, b as f32 * TILE, (b + 1) as f32 * TILE);
                    d = d.min((p - v2(cx, cz)).len());
                }
            }
        }
        d
    }

    /// Like `circle_blocked`, for cars: they can roll into shallow water, but
    /// not through the railing where a road runs along it.
    pub fn car_blocked(&self, x: f32, z: f32, r: f32) -> bool {
        let size = self.size_m();
        if x - r < 0.0 || z - r < 0.0 || x + r > size.x || z + r > size.z {
            return true;
        }
        let on_road = self
            .tile((x / TILE).floor() as i32, (z / TILE).floor() as i32)
            .is_road();
        self.circle_hits_tile(x, z, r, |t| t == Tile::Building || (on_road && t == Tile::Water))
            || self.water_depth(v2(x, z)) > 0.0 && self.circle_hits_tile(x, z, r, Tile::is_road)
            || self.prop_hit(x, z, r).is_some()
    }

    /// How deep a circle at (x, z) reaches into anything a car cannot enter:
    /// buildings, props and the map edge. 0 when it is free.
    pub fn circle_penetration(&self, x: f32, z: f32, r: f32) -> f32 {
        let size = self.size_m();
        let mut pen = (r - x).max(r - z).max(x + r - size.x).max(z + r - size.z).max(0.0);
        let (i0, i1) = (((x - r) / TILE).floor() as i32, ((x + r) / TILE).floor() as i32);
        let (j0, j1) = (((z - r) / TILE).floor() as i32, ((z + r) / TILE).floor() as i32);
        for j in j0..=j1 {
            for i in i0..=i1 {
                if self.tile(i, j) != Tile::Building {
                    continue;
                }
                let cx = clamp(x, i as f32 * TILE, (i + 1) as f32 * TILE);
                let cz = clamp(z, j as f32 * TILE, (j + 1) as f32 * TILE);
                let d = ((cx - x).powi(2) + (cz - z).powi(2)).sqrt();
                pen = pen.max(r - d);
            }
        }
        for j in j0 - 1..=j1 + 1 {
            for i in i0 - 1..=i1 + 1 {
                if !self.in_bounds(i, j) {
                    continue;
                }
                for &pi in &self.prop_grid[self.idx(i, j)] {
                    let pi = pi as usize;
                    if self.prop_broken[pi] {
                        continue;
                    }
                    let p = &self.props[pi];
                    let d = ((p.x - x).powi(2) + (p.z - z).powi(2)).sqrt();
                    pen = pen.max(r + p.kind.radius() - d);
                }
            }
        }
        pen
    }

    fn circle_hits_tile(&self, x: f32, z: f32, r: f32, solid: impl Fn(Tile) -> bool) -> bool {
        let i0 = ((x - r) / TILE).floor() as i32;
        let i1 = ((x + r) / TILE).floor() as i32;
        let j0 = ((z - r) / TILE).floor() as i32;
        let j1 = ((z + r) / TILE).floor() as i32;
        for j in j0..=j1 {
            for i in i0..=i1 {
                if !solid(self.tile(i, j)) {
                    continue;
                }
                let cx = clamp(x, i as f32 * TILE, (i + 1) as f32 * TILE);
                let cz = clamp(z, j as f32 * TILE, (j + 1) as f32 * TILE);
                if (cx - x).powi(2) + (cz - z).powi(2) < r * r {
                    return true;
                }
            }
        }
        false
    }

    /// The intact prop a circle at (x, z) overlaps, if any.
    pub fn prop_hit(&self, x: f32, z: f32, r: f32) -> Option<usize> {
        let i0 = ((x - r) / TILE).floor() as i32;
        let i1 = ((x + r) / TILE).floor() as i32;
        let j0 = ((z - r) / TILE).floor() as i32;
        let j1 = ((z + r) / TILE).floor() as i32;
        // Props: the Christmas tree is big, so look one extra tile around.
        for j in j0 - 1..=j1 + 1 {
            for i in i0 - 1..=i1 + 1 {
                if !self.in_bounds(i, j) {
                    continue;
                }
                for &pi in &self.prop_grid[self.idx(i, j)] {
                    let pi = pi as usize;
                    if self.prop_broken[pi] {
                        continue;
                    }
                    let p = &self.props[pi];
                    let rr = r + p.kind.radius();
                    if (p.x - x).powi(2) + (p.z - z).powi(2) < rr * rr {
                        return Some(pi);
                    }
                }
            }
        }
        None
    }

    /// Building containing the point (x, y, z), if any.
    pub fn building_at_point(&self, x: f32, y: f32, z: f32) -> Option<usize> {
        let b = self.building_at((x / TILE).floor() as i32, (z / TILE).floor() as i32)?;
        (y < self.roof(b)).then_some(b)
    }

    /// Height of the top of a building, or of what is left of it.
    pub fn roof(&self, b: usize) -> f32 {
        self.base(b)
            + if self.razed[b] {
                RUBBLE
            } else {
                self.buildings[b].height
            }
    }

    /// Turn a building into rubble, or put it up again.
    pub fn set_razed(&mut self, b: usize, razed: bool) {
        self.razed[b] = razed;
        let top = self.roof(b);
        let (x0, z0, x1, z1) = {
            let b = &self.buildings[b];
            (b.x0, b.z0, b.x1, b.z1)
        };
        for j in z0..z1 {
            for i in x0..x1 {
                let k = self.idx(i, j);
                self.terrain.tops[k] = top;
            }
        }
    }

    /// Apply damage to a prop. Returns true when this destroyed it.
    pub fn damage_prop(&mut self, pi: usize, dmg: f32) -> bool {
        if self.prop_broken[pi] || self.props[pi].kind.max_hp().is_none() {
            return false;
        }
        self.prop_hp[pi] -= dmg;
        if self.prop_hp[pi] <= 0.0 {
            self.prop_broken[pi] = true;
            return true;
        }
        false
    }

    /// Rebuild all derived lookup tables after tiles/buildings/props change.
    fn finalize(&mut self) {
        let n = (self.w * self.h) as usize;
        self.compute_seasons();
        self.vcol = vec![false; self.w as usize];
        for &x in &self.vroads {
            self.vcol[x as usize] = true;
        }
        self.hrow = vec![false; self.h as usize];
        for &z in &self.hroads {
            self.hrow[z as usize] = true;
        }
        self.bld = vec![0; n];
        for (bi, b) in self.buildings.iter().enumerate() {
            for j in b.z0..b.z1 {
                for i in b.x0..b.x1 {
                    if self.in_bounds(i, j) {
                        let k = self.idx(i, j);
                        self.bld[k] = (bi + 1) as u16;
                    }
                }
            }
        }
        self.razed = vec![false; self.buildings.len()];
        self.raise_hills();
        let roofs = (0..self.buildings.len()).map(|k| self.base(k) + self.buildings[k].height);
        self.skyline = roofs.fold(0.0, f32::max);
        self.place_signals();
        self.prop_broken = vec![false; self.props.len()];
        self.prop_hp = self
            .props
            .iter()
            .map(|p| p.kind.max_hp().unwrap_or(f32::INFINITY))
            .collect();
        self.prop_grid = vec![Vec::new(); n];
        self.ped_block = vec![false; n];
        for (pi, p) in self.props.iter().enumerate() {
            let i = (p.x / TILE).floor() as i32;
            let j = (p.z / TILE).floor() as i32;
            if !self.in_bounds(i, j) {
                continue;
            }
            let k = self.idx(i, j);
            self.prop_grid[k].push(pi as u32);
            let reach = match p.kind {
                PropKind::Lamp | PropKind::Signal => -1,
                PropKind::XmasTree => 1,
                _ => 0,
            };
            for dj in -reach..=reach {
                for di in -reach..=reach {
                    if self.in_bounds(i + di, j + dj) {
                        let k = self.idx(i + di, j + dj);
                        self.ped_block[k] = true;
                    }
                }
            }
        }
    }

    /// Traffic lights at the busier crossings in town: those with zebra
    /// crossings on all four sides. Always added after all other props, so
    /// prop numbers in saved games stay valid.
    fn place_signals(&mut self) {
        self.signal_at = vec![0; (self.w * self.h) as usize];
        for &x in &self.vroads.clone() {
            for &z in &self.hroads.clone() {
                let zebras = self.tile(x, z - 1) == Tile::CrossV
                    && self.tile(x, z + 2) == Tile::CrossV
                    && self.tile(x - 1, z) == Tile::CrossH
                    && self.tile(x + 2, z) == Tile::CrossH;
                if !zebras || hash2(x, z) % 5 >= 3 {
                    continue;
                }
                let si = self.signals.len();
                self.signals.push(Signal {
                    x,
                    z,
                    offset: hashf(hash2(z, x)) * 24.0,
                });
                for (i, j) in [(x, z), (x + 1, z), (x, z + 1), (x + 1, z + 1)] {
                    let k = self.idx(i, j);
                    self.signal_at[k] = si as u16 + 1;
                }
                // One post per approach, on the right before the zebra.
                let c = v2((x + 1) as f32, (z + 1) as f32) * TILE;
                for d in 0..4 {
                    let f = V2::from_yaw(dir_yaw(d));
                    let p = c - f * (2.0 * TILE + 0.4) + f.right() * (TILE + 0.5);
                    let at = self.tile((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32);
                    if at != Tile::Sidewalk && at != Tile::Ground {
                        continue; // no room for a post, e.g. at the river
                    }
                    self.signal_posts.push((self.props.len(), si));
                    self.props.push(Prop {
                        kind: PropKind::Signal,
                        x: p.x,
                        z: p.z,
                        // Facing the traffic it is for.
                        rot: dir_yaw((d + 2) % 4),
                    });
                }
            }
        }
    }

    /// The traffic lights controlling an intersection tile.
    pub fn signal(&self, i: i32, j: i32) -> Option<&Signal> {
        if !self.in_bounds(i, j) {
            return None;
        }
        let k = self.signal_at[self.idx(i, j)];
        (k > 0).then(|| &self.signals[k as usize - 1])
    }

    /// Does a building stand between this point and the sun?
    pub fn in_shade(&self, p: V3, sun: V3) -> bool {
        let flat = v2(sun.x, sun.z);
        let run = flat.len();
        if sun.y <= 0.0 || run < 1e-3 {
            return false;
        }
        // Step through the tiles the ray crosses on the map.
        let dir = flat * (1.0 / run);
        let climb = sun.y / run;
        let (mut i, mut j) = ((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32);
        let step = |d: f32| if d > 0.0 { 1 } else { -1 };
        let (si, sj) = (step(dir.x), step(dir.z));
        let first = |x: f32, i: i32, d: f32| {
            if d.abs() < 1e-6 {
                f32::INFINITY
            } else {
                ((i + (d > 0.0) as i32) as f32 * TILE - x) / d
            }
        };
        let (mut tx, mut tz) = (first(p.x, i, dir.x), first(p.z, j, dir.z));
        let (dx, dz) = (TILE / dir.x.abs().max(1e-6), TILE / dir.z.abs().max(1e-6));
        let far = ((self.skyline - p.y) / climb).min(140.0);
        loop {
            let t = tx.min(tz);
            if t > far {
                return false;
            }
            if tx < tz {
                i += si;
                tx += dx;
            } else {
                j += sj;
                tz += dz;
            }
            if !self.in_bounds(i, j) {
                return false;
            }
            // The ray is lowest where it enters the tile.
            if p.y + t * climb < self.terrain.tops[self.idx(i, j)] {
                return true;
            }
        }
    }

    // ------------------------------------------------------------------
    // Generation
    // ------------------------------------------------------------------

    pub fn generate(seed: u64, size: i32) -> World {
        let size = size.max(32);
        let mut rng = Rng::new(seed);
        let mut w = World::empty(seed, size, size);
        let side = size as f32 * TILE;
        let center = v2(side * 0.5, side * 0.5);
        // Winter holds the centre (and the Christmas tree); the other seasons
        // sit around it in their natural order.
        let a0 = rng.rangef(0.0, std::f32::consts::TAU);
        w.districts = vec![District {
            x: center.x,
            z: center.z,
            season: Season::Winter,
        }];
        for (k, season) in [Season::Spring, Season::Summer, Season::Autumn].into_iter().enumerate() {
            let p = center + V2::from_yaw(a0 + k as f32 * std::f32::consts::TAU / 3.0) * (side * 0.36);
            w.districts.push(District { x: p.x, z: p.z, season });
        }
        w.compute_seasons();

        w.vroads = road_lines(&mut rng, size);
        w.hroads = road_lines(&mut rng, size);
        for &x0 in &w.vroads.clone() {
            for z in 0..w.h {
                w.set(x0, z, Tile::RoadV);
                w.set(x0 + 1, z, Tile::RoadV);
            }
        }
        for &z0 in &w.hroads.clone() {
            for x in 0..w.w {
                for z in [z0, z0 + 1] {
                    let t = if w.tile(x, z) == Tile::RoadV {
                        Tile::Cross
                    } else {
                        Tile::RoadH
                    };
                    w.set(x, z, t);
                }
            }
        }

        // Blocks between the roads.
        let mut blocks = Vec::new();
        for xs in w.vroads.windows(2) {
            for zs in w.hroads.windows(2) {
                blocks.push((xs[0] + 2, zs[0] + 2, xs[1], zs[1]));
            }
        }
        let mid = |b: &(i32, i32, i32, i32)| v2((b.0 + b.2) as f32 * 0.5 * TILE, (b.1 + b.3) as f32 * 0.5 * TILE);
        let xmas_block = blocks
            .iter()
            .enumerate()
            .min_by(|a, b| (mid(a.1) - center).len().total_cmp(&(mid(b.1) - center).len()))
            .map(|(i, _)| i);
        let mut urban_blocks = Vec::new();
        for (bi, b) in blocks.iter().enumerate() {
            let m = mid(b);
            // 1 in the centre, 0 at the edge, with noise so the city is not a disc.
            let urban = 1.0 - (m - center).len() / (side * 0.5) + (noise2(m.x * 0.01, m.z * 0.01) - 0.5) * 0.35;
            let zone = if Some(bi) == xmas_block {
                Zone::Xmas
            } else if urban > 0.55 {
                Zone::City(clamp((urban - 0.55) / 0.45, 0.0, 1.0))
            } else if urban > 0.32 {
                Zone::Suburb
            } else {
                Zone::Country
            };
            if !matches!(zone, Zone::Country) {
                urban_blocks.push(bi);
            }
            w.fill_block(&mut rng, *b, zone);
        }
        let coast = Coast::new(seed, size);
        w.carve_sea(&coast);
        // Zebra crossings next to intersections that have a town block nearby.
        for &x0 in &w.vroads.clone() {
            for &z0 in &w.hroads.clone() {
                let town = [(x0 - 1, z0 - 1), (x0 + 2, z0 - 1), (x0 - 1, z0 + 2), (x0 + 2, z0 + 2)]
                    .iter()
                    .any(|&(i, j)| w.tile(i, j) == Tile::Sidewalk);
                if !town {
                    continue;
                }
                for (x, z) in [(x0, z0 - 1), (x0 + 1, z0 - 1), (x0, z0 + 2), (x0 + 1, z0 + 2)] {
                    if w.tile(x, z) == Tile::RoadV {
                        w.set(x, z, Tile::CrossV);
                    }
                }
                for (x, z) in [(x0 - 1, z0), (x0 - 1, z0 + 1), (x0 + 2, z0), (x0 + 2, z0 + 1)] {
                    if w.tile(x, z) == Tile::RoadH {
                        w.set(x, z, Tile::CrossH);
                    }
                }
            }
        }
        w.carve_river(&mut rng, &coast);
        w.place_lamps();
        w.place_forest(&mut rng);
        w.finalize();
        w
    }

    fn fill_block(&mut self, rng: &mut Rng, b: (i32, i32, i32, i32), zone: Zone) {
        let (x0, z0, x1, z1) = b;
        let town = !matches!(zone, Zone::Country);
        for j in z0..z1 {
            for i in x0..x1 {
                let edge = i == x0 || j == z0 || i == x1 - 1 || j == z1 - 1;
                self.set(i, j, if edge && town { Tile::Sidewalk } else { Tile::Ground });
            }
        }
        let (ix0, iz0, ix1, iz1) = if town {
            (x0 + 1, z0 + 1, x1 - 1, z1 - 1)
        } else {
            (x0, z0, x1, z1)
        };
        if ix1 - ix0 < 2 || iz1 - iz0 < 2 {
            return;
        }
        let roll = rng.f32();
        match zone {
            Zone::Xmas => self.make_plaza(rng, ix0, iz0, ix1, iz1, true),
            Zone::City(downtown) => {
                if roll < 0.15 {
                    self.make_park(rng, ix0, iz0, ix1, iz1);
                } else if roll < 0.23 {
                    self.make_plaza(rng, ix0, iz0, ix1, iz1, false);
                } else {
                    self.split_lots(rng, ix0, iz0, ix1, iz1, downtown, 0);
                }
            }
            Zone::Suburb => {
                if roll < 0.2 {
                    self.make_park(rng, ix0, iz0, ix1, iz1);
                } else {
                    self.split_lots(rng, ix0, iz0, ix1, iz1, -1.0, 0);
                }
            }
            Zone::Country => {
                if roll < 0.42 {
                    self.make_forest(rng, ix0, iz0, ix1, iz1);
                } else if roll < 0.75 {
                    self.make_field(rng, ix0, iz0, ix1, iz1);
                } else {
                    self.make_meadow(rng, ix0, iz0, ix1, iz1);
                }
            }
        }
    }

    /// Split a block into lots with buildings. `downtown` in 0..1 makes them
    /// taller; a negative value means suburbs: small houses and gardens.
    #[allow(clippy::too_many_arguments)]
    fn split_lots(&mut self, rng: &mut Rng, x0: i32, z0: i32, x1: i32, z1: i32, downtown: f32, depth: u32) {
        let suburb = downtown < 0.0;
        let (bw, bh) = (x1 - x0, z1 - z0);
        let max_lot = if suburb { rng.range(2, 4) } else { rng.range(3, 7) };
        let horizontal = bw >= bh;
        let long = if horizontal { bw } else { bh };
        if depth < 6 && long > max_lot && long >= 4 {
            let alley = !suburb && long >= 8 && rng.chance(0.35);
            let gap = alley as i32;
            let cut = rng.range(2, long - 1 - gap);
            if horizontal {
                self.split_lots(rng, x0, z0, x0 + cut, z1, downtown, depth + 1);
                if alley {
                    for j in z0..z1 {
                        self.set(x0 + cut, j, Tile::Plaza);
                    }
                }
                self.split_lots(rng, x0 + cut + gap, z0, x1, z1, downtown, depth + 1);
            } else {
                self.split_lots(rng, x0, z0, x1, z0 + cut, downtown, depth + 1);
                if alley {
                    for i in x0..x1 {
                        self.set(i, z0 + cut, Tile::Plaza);
                    }
                }
                self.split_lots(rng, x0, z0 + cut + gap, x1, z1, downtown, depth + 1);
            }
            return;
        }
        if suburb && rng.chance(0.45) {
            // A garden: a tree or two and a bush.
            for _ in 0..rng.range(1, 3) {
                let kind = if rng.chance(0.6) { PropKind::Oak } else { PropKind::Bush };
                self.add_prop(rng, kind, x0, z0, x1, z1);
            }
            return;
        }
        let floors = if suburb {
            1 + rng.range(0, 2)
        } else {
            2 + rng.range(0, 4) + (downtown * downtown * rng.range(0, 16) as f32) as i32
        };
        let height = floors as f32 * 3.0 + 1.0;
        let base = rng.pick(&BUILDING_PALETTE);
        let jit = rng.rangef(0.88, 1.08);
        let color = v3(
            clamp(base.x * jit, 0.0, 1.0),
            clamp(base.y * jit, 0.0, 1.0),
            clamp(base.z * jit, 0.0, 1.0),
        );
        for j in z0..z1 {
            for i in x0..x1 {
                self.set(i, j, Tile::Building);
            }
        }
        self.buildings.push(Building {
            x0,
            z0,
            x1,
            z1,
            height,
            color,
        });
    }

    /// A tree or bush at a random spot inside a tile rectangle.
    fn add_prop(&mut self, rng: &mut Rng, kind: PropKind, x0: i32, z0: i32, x1: i32, z1: i32) {
        let x = rng.rangef(x0 as f32 * TILE + 1.2, x1 as f32 * TILE - 1.2);
        let z = rng.rangef(z0 as f32 * TILE + 1.2, z1 as f32 * TILE - 1.2);
        self.props.push(Prop {
            kind,
            x,
            z,
            rot: rng.rangef(0.0, std::f32::consts::TAU),
        });
    }

    /// Snowmen only make sense where it is winter; elsewhere a bush.
    fn decoration(&self, x: f32, z: f32) -> PropKind {
        if self.season_at(x, z) == Season::Winter {
            PropKind::Snowman
        } else {
            PropKind::Bush
        }
    }

    fn make_park(&mut self, rng: &mut Rng, x0: i32, z0: i32, x1: i32, z1: i32) {
        let mx = (x0 + x1) / 2;
        let mz = (z0 + z1) / 2;
        for i in x0..x1 {
            self.set(i, mz, Tile::Sidewalk);
        }
        for j in z0..z1 {
            self.set(mx, j, Tile::Sidewalk);
        }
        for j in z0..z1 {
            for i in x0..x1 {
                let c = v2((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE);
                if self.tile(i, j) == Tile::Sidewalk {
                    let beside_path = i == mx + 1 || j == mz + 1;
                    if beside_path && rng.chance(0.18) {
                        let rot = if i == mx + 1 { std::f32::consts::FRAC_PI_2 } else { 0.0 };
                        self.props.push(Prop {
                            kind: PropKind::Bench,
                            x: c.x,
                            z: c.z,
                            rot,
                        });
                    }
                    continue;
                }
                let r = rng.f32();
                if r < 0.45 {
                    let kind = if rng.chance(0.5) { PropKind::Tree } else { PropKind::Oak };
                    self.props.push(Prop {
                        kind,
                        x: c.x + rng.rangef(-1.0, 1.0),
                        z: c.z + rng.rangef(-1.0, 1.0),
                        rot: rng.rangef(0.0, std::f32::consts::TAU),
                    });
                } else if r < 0.5 {
                    self.props.push(Prop {
                        kind: self.decoration(c.x, c.z),
                        x: c.x,
                        z: c.z,
                        rot: rng.rangef(0.0, std::f32::consts::TAU),
                    });
                }
            }
        }
    }

    fn make_plaza(&mut self, rng: &mut Rng, x0: i32, z0: i32, x1: i32, z1: i32, xmas: bool) {
        for j in z0..z1 {
            for i in x0..x1 {
                self.set(i, j, Tile::Plaza);
            }
        }
        for (i, j) in [(x0, z0), (x1 - 1, z0), (x0, z1 - 1), (x1 - 1, z1 - 1)] {
            self.props.push(Prop {
                kind: PropKind::Tree,
                x: (i as f32 + 0.5) * TILE,
                z: (j as f32 + 0.5) * TILE,
                rot: rng.rangef(0.0, std::f32::consts::TAU),
            });
        }
        let cx = (x0 + x1) as f32 * 0.5 * TILE;
        let cz = (z0 + z1) as f32 * 0.5 * TILE;
        if xmas {
            self.props.push(Prop {
                kind: PropKind::XmasTree,
                x: cx,
                z: cz,
                rot: 0.0,
            });
        } else if rng.chance(0.5) {
            self.props.push(Prop {
                kind: self.decoration(cx, cz),
                x: cx,
                z: cz,
                rot: rng.rangef(0.0, std::f32::consts::TAU),
            });
        }
    }

    /// Dense woods: pines and leafy trees on a forest floor.
    fn make_forest(&mut self, rng: &mut Rng, x0: i32, z0: i32, x1: i32, z1: i32) {
        let pines = rng.rangef(0.25, 0.85);
        for j in z0..z1 {
            for i in x0..x1 {
                // A grass verge along the roads: you can pull off the road,
                // and the tree line is a clear edge.
                if i == x0 || j == z0 || i == x1 - 1 || j == z1 - 1 {
                    continue;
                }
                self.set(i, j, Tile::Forest);
                for _ in 0..2 {
                    if rng.chance(0.42) {
                        let kind = if rng.chance(pines) {
                            PropKind::Tree
                        } else {
                            PropKind::Oak
                        };
                        self.add_prop(rng, kind, i, j, i + 1, j + 1);
                    }
                }
            }
        }
    }

    /// Farm field, sometimes with a farmhouse in a corner.
    fn make_field(&mut self, rng: &mut Rng, x0: i32, z0: i32, x1: i32, z1: i32) {
        for j in z0..z1 {
            for i in x0..x1 {
                self.set(i, j, Tile::Field);
            }
        }
        if rng.chance(0.4) && x1 - x0 >= 6 && z1 - z0 >= 6 {
            let (hx, hz) = (
                if rng.chance(0.5) { x0 + 1 } else { x1 - 4 },
                if rng.chance(0.5) { z0 + 1 } else { z1 - 4 },
            );
            for j in hz - 1..hz + 4 {
                for i in hx - 1..hx + 4 {
                    self.set(i, j, Tile::Ground);
                }
            }
            for j in hz..hz + 3 {
                for i in hx..hx + 2 {
                    self.set(i, j, Tile::Building);
                }
            }
            self.buildings.push(Building {
                x0: hx,
                z0: hz,
                x1: hx + 2,
                z1: hz + 3,
                height: 4.0,
                color: rng.pick(&[v3(0.62, 0.22, 0.18), v3(0.85, 0.80, 0.70), v3(0.55, 0.40, 0.28)]),
            });
            self.add_prop(rng, PropKind::Oak, hx + 2, hz - 1, hx + 4, hz + 1);
        }
    }

    /// Open grass with a pond and a few trees.
    fn make_meadow(&mut self, rng: &mut Rng, x0: i32, z0: i32, x1: i32, z1: i32) {
        let (cx, cz) = ((x0 + x1) as f32 * 0.5, (z0 + z1) as f32 * 0.5);
        if rng.chance(0.6) {
            let rx = (x1 - x0) as f32 * rng.rangef(0.2, 0.34);
            let rz = (z1 - z0) as f32 * rng.rangef(0.2, 0.34);
            for j in z0..z1 {
                for i in x0..x1 {
                    let dx = (i as f32 + 0.5 - cx) / rx;
                    let dz = (j as f32 + 0.5 - cz) / rz;
                    if dx * dx + dz * dz < 1.0 {
                        self.set(i, j, Tile::Water);
                    }
                }
            }
        }
        for _ in 0..rng.range(3, 9) {
            let kind = rng.pick(&[PropKind::Oak, PropKind::Oak, PropKind::Bush, PropKind::Tree]);
            self.add_prop(rng, kind, x0, z0, x1, z1);
        }
        // Trees must not stand in the pond.
        let props = std::mem::take(&mut self.props);
        self.props = props
            .into_iter()
            .filter(|p| self.tile((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32) != Tile::Water)
            .collect();
    }

    /// A winding river across the map, away from the centre. Roads cross it on
    /// bridges (their tiles stay road); buildings and props in its way go.
    fn carve_river(&mut self, rng: &mut Rng, coast: &Coast) {
        // Rivers flow into the sea.
        let along_x = coast.side.is_multiple_of(2);
        let (len, across) = if along_x { (self.w, self.h) } else { (self.h, self.w) };
        let base = across as f32
            * if rng.chance(0.5) {
                rng.rangef(0.14, 0.28)
            } else {
                rng.rangef(0.72, 0.86)
            };
        let amp = across as f32 * 0.07;
        let (f1, f2) = (rng.rangef(0.03, 0.06), rng.rangef(0.09, 0.15));
        let phase = rng.rangef(0.0, std::f32::consts::TAU);
        let half_width = rng.rangef(1.3, 1.9);
        let mut t = 0.0;
        while t < len as f32 {
            let c = base + amp * (t * f1 + phase).sin() + amp * 0.4 * (t * f2).sin();
            let lo = (c - half_width).floor() as i32;
            let hi = (c + half_width).ceil() as i32;
            for a in lo..hi {
                let (i, j) = if along_x { (t as i32, a) } else { (a, t as i32) };
                let k = a as f32 + 0.5;
                if (k - c).abs() <= half_width && self.in_bounds(i, j) && !self.tile(i, j).is_road() {
                    self.set(i, j, Tile::Water);
                }
            }
            t += 0.25;
        }
        self.clear_drowned();
    }

    /// Remove buildings and props that water or a beach has taken the place of.
    fn clear_drowned(&mut self) {
        let mut kept = Vec::new();
        for b in std::mem::take(&mut self.buildings) {
            let gone = |i, j| matches!(self.tile(i, j), Tile::Water | Tile::Sand);
            if (b.z0..b.z1).any(|j| (b.x0..b.x1).any(|i| gone(i, j))) {
                for j in b.z0..b.z1 {
                    for i in b.x0..b.x1 {
                        if self.tile(i, j) == Tile::Building {
                            self.set(i, j, Tile::Ground);
                        }
                    }
                }
            } else {
                kept.push(b);
            }
        }
        self.buildings = kept;
        // Keep props clear of the water and its edge.
        let props = std::mem::take(&mut self.props);
        self.props = props
            .into_iter()
            .filter(|p| {
                let r = p.kind.radius();
                let at = |x: f32, z: f32| self.tile((x / TILE).floor() as i32, (z / TILE).floor() as i32);
                at(p.x, p.z) != Tile::Sand
                    && [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)]
                        .iter()
                        .all(|&(dx, dz)| at(p.x + dx, p.z + dz) != Tile::Water)
            })
            .collect();
    }

    /// Flood one side of the map, with a beach along the shore. Pieces of road
    /// that would run into the sea are removed up to the next crossing, so
    /// traffic never meets a dead end in the middle of nowhere.
    fn carve_sea(&mut self, coast: &Coast) {
        let sea = |i: i32, j: i32| coast.reach(i, j);
        let wet = |i: i32, j: i32| sea(i, j) > -1.0;
        let mut keep = vec![false; (self.w * self.h) as usize];
        // Crossings that stay need at least one road that stays.
        for z in self.hroads.clone() {
            for v in self.vroads.clone().windows(2) {
                let span = || (v[0]..v[1] + 2).flat_map(|i| [(i, z), (i, z + 1)]);
                if !span().any(|(i, j)| wet(i, j)) {
                    span().for_each(|(i, j)| keep[(j * self.w + i) as usize] = true);
                }
            }
        }
        for x in self.vroads.clone() {
            for h in self.hroads.clone().windows(2) {
                let span = || (h[0]..h[1] + 2).flat_map(|j| [(x, j), (x + 1, j)]);
                if !span().any(|(i, j)| wet(i, j)) {
                    span().for_each(|(i, j)| keep[(j * self.w + i) as usize] = true);
                }
            }
        }
        for j in 0..self.h {
            for i in 0..self.w {
                let road = self.tile(i, j).is_road();
                if road && (keep[(j * self.w + i) as usize] || !coast.near(i, j)) {
                    continue;
                }
                let depth = sea(i, j);
                if depth > 0.0 {
                    self.set(i, j, Tile::Water);
                } else if depth > -2.6 {
                    self.set(i, j, Tile::Sand);
                } else if road {
                    self.set(i, j, Tile::Ground);
                }
            }
        }
        self.clear_drowned();
    }

    /// Street lamps along every sidewalk that borders a road.
    fn place_lamps(&mut self) {
        for j in 0..self.h {
            for i in 0..self.w {
                if self.tile(i, j) != Tile::Sidewalk {
                    continue;
                }
                for (d, &(dx, dz)) in DIRS.iter().enumerate() {
                    if !self.tile(i + dx, j + dz).is_road() {
                        continue;
                    }
                    let along = if dx != 0 { j } else { i };
                    if along % 4 == 0 {
                        let c = v2((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE);
                        self.props.push(Prop {
                            kind: PropKind::Lamp,
                            x: c.x + dx as f32 * 1.6,
                            z: c.z + dz as f32 * 1.6,
                            rot: dir_yaw(d),
                        });
                    }
                    break;
                }
            }
        }
    }

    /// Woods outside the city limits.
    fn place_forest(&mut self, rng: &mut Rng) {
        let size = self.size_m();
        let n = (size.x * 1.2) as i32;
        for _ in 0..n {
            let (x, z);
            loop {
                let px = rng.rangef(-MARGIN, size.x + MARGIN);
                let pz = rng.rangef(-MARGIN, size.z + MARGIN);
                let t = self.tile((px / TILE).floor() as i32, (pz / TILE).floor() as i32);
                if matches!(t, Tile::Water | Tile::Sand) {
                    continue; // the sea goes on out there
                }
                if px < -3.0 || pz < -3.0 || px > size.x + 3.0 || pz > size.z + 3.0 {
                    x = px;
                    z = pz;
                    break;
                }
            }
            let kind = if rng.chance(0.6) { PropKind::Tree } else { PropKind::Oak };
            self.props.push(Prop {
                kind,
                x,
                z,
                rot: rng.rangef(0.0, std::f32::consts::TAU),
            });
        }
    }

    // ------------------------------------------------------------------
    // Persistence (plain text, so the map can be inspected or edited)
    // ------------------------------------------------------------------

    pub fn to_text(&self) -> String {
        let mut s = String::new();
        let join = |v: &[i32]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(" ");
        let _ = writeln!(s, "{FILE_MAGIC}");
        let _ = writeln!(s, "seed {}", self.seed);
        let _ = writeln!(s, "size {} {}", self.w, self.h);
        let ds: Vec<String> = self
            .districts
            .iter()
            .map(|d| format!("{:.1} {:.1} {}", d.x, d.z, d.season.ch()))
            .collect();
        let _ = writeln!(s, "districts {}", ds.join(" "));
        let _ = writeln!(s, "vroads {}", join(&self.vroads));
        let _ = writeln!(s, "hroads {}", join(&self.hroads));
        let _ = writeln!(s, "map");
        for j in 0..self.h {
            let row: String = (0..self.w).map(|i| self.tile(i, j).ch()).collect();
            let _ = writeln!(s, "{row}");
        }
        let _ = writeln!(s, "buildings {}", self.buildings.len());
        for b in &self.buildings {
            let _ = writeln!(
                s,
                "{} {} {} {} {:.1} {:.3} {:.3} {:.3}",
                b.x0, b.z0, b.x1, b.z1, b.height, b.color.x, b.color.y, b.color.z
            );
        }
        let saved = || self.props.iter().filter(|p| p.kind != PropKind::Signal);
        let _ = writeln!(s, "props {}", saved().count());
        for p in saved() {
            let _ = writeln!(s, "{} {:.2} {:.2} {:.3}", p.kind.ch(), p.x, p.z, p.rot);
        }
        let _ = writeln!(s, "end");
        s
    }

    pub fn from_text(text: &str) -> Result<World, String> {
        let mut lines = text.lines();
        let mut next = |what: &str| {
            lines
                .next()
                .ok_or_else(|| format!("unexpected end of file, expected {what}"))
        };
        let version = match next("header")?.trim() {
            FILE_MAGIC | FILE_MAGIC_V2 => 2,
            FILE_MAGIC_V1 => 1,
            _ => return Err("not a winter-city map (bad header)".into()),
        };
        let kv = |line: &str, key: &str| -> Result<Vec<String>, String> {
            let mut it = line.split_whitespace();
            if it.next() != Some(key) {
                return Err(format!("expected '{key}', got '{line}'"));
            }
            Ok(it.map(String::from).collect())
        };
        let num = |s: &str| s.parse::<f64>().map_err(|e| format!("bad number '{s}': {e}"));
        let seed = kv(next("seed")?, "seed")?
            .first()
            .ok_or("missing seed")?
            .parse::<u64>()
            .map_err(|e| e.to_string())?;
        let size = kv(next("size")?, "size")?;
        if size.len() != 2 {
            return Err("size needs two values".into());
        }
        let (w, h) = (num(&size[0])? as i32, num(&size[1])? as i32);
        if !(8..=1024).contains(&w) || !(8..=1024).contains(&h) {
            return Err(format!("unsupported map size {w}x{h}"));
        }
        let mut world = World::empty(seed, w, h);
        if version >= 2 {
            let d = kv(next("districts")?, "districts")?;
            if d.is_empty() || d.len() % 3 != 0 {
                return Err("districts need x z season triples".into());
            }
            world.districts = d
                .chunks(3)
                .map(|c| {
                    Ok(District {
                        x: num(&c[0])? as f32,
                        z: num(&c[1])? as f32,
                        season: c[2]
                            .chars()
                            .next()
                            .and_then(Season::from_ch)
                            .ok_or_else(|| format!("bad season '{}'", c[2]))?,
                    })
                })
                .collect::<Result<_, String>>()?;
        }
        let ints = |v: Vec<String>, lim: i32| -> Result<Vec<i32>, String> {
            v.iter()
                .map(|s| {
                    let x = num(s)? as i32;
                    if x < 0 || x + 1 >= lim {
                        Err(format!("road index {x} out of range"))
                    } else {
                        Ok(x)
                    }
                })
                .collect()
        };
        world.vroads = ints(kv(next("vroads")?, "vroads")?, w)?;
        world.hroads = ints(kv(next("hroads")?, "hroads")?, h)?;
        kv(next("map")?, "map")?;
        for j in 0..h {
            let row = next("map row")?;
            let chars: Vec<char> = row.chars().collect();
            if chars.len() != w as usize {
                return Err(format!("map row {j} has {} tiles, expected {w}", chars.len()));
            }
            for (i, c) in chars.into_iter().enumerate() {
                let t = Tile::from_ch(c).ok_or_else(|| format!("unknown tile '{c}' in row {j}"))?;
                world.set(i as i32, j, t);
            }
        }
        let nb = num(kv(next("buildings")?, "buildings")?.first().ok_or("missing count")?)? as usize;
        for _ in 0..nb {
            let f: Vec<f64> = next("building")?
                .split_whitespace()
                .map(num)
                .collect::<Result<_, _>>()?;
            if f.len() != 8 {
                return Err("building line needs 8 values".into());
            }
            world.buildings.push(Building {
                x0: f[0] as i32,
                z0: f[1] as i32,
                x1: f[2] as i32,
                z1: f[3] as i32,
                height: f[4] as f32,
                color: v3(f[5] as f32, f[6] as f32, f[7] as f32),
            });
        }
        let np = num(kv(next("props")?, "props")?.first().ok_or("missing count")?)? as usize;
        for _ in 0..np {
            let line = next("prop")?;
            let mut it = line.split_whitespace();
            let kind = it
                .next()
                .and_then(|k| k.chars().next())
                .and_then(PropKind::from_ch)
                .ok_or_else(|| format!("bad prop line '{line}'"))?;
            let f: Vec<f64> = it.map(num).collect::<Result<_, _>>()?;
            if f.len() != 3 {
                return Err(format!("bad prop line '{line}'"));
            }
            world.props.push(Prop {
                kind,
                x: f[0] as f32,
                z: f[1] as f32,
                rot: f[2] as f32,
            });
        }
        world.finalize();
        Ok(world)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, self.to_text())
    }

    pub fn load(path: &Path) -> Result<World, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        World::from_text(&text)
    }
}

const BUILDING_PALETTE: [V3; 10] = [
    v3(0.56, 0.28, 0.22), // brick
    v3(0.80, 0.72, 0.58), // beige
    v3(0.56, 0.57, 0.60), // concrete
    v3(0.52, 0.62, 0.72), // pale blue
    v3(0.84, 0.70, 0.40), // ochre
    v3(0.47, 0.60, 0.52), // sage
    v3(0.82, 0.82, 0.80), // white panels
    v3(0.42, 0.32, 0.27), // dark brown
    v3(0.78, 0.56, 0.56), // dusty pink
    v3(0.65, 0.45, 0.30), // terracotta
];

/// Positions of parallel two-tile roads across the whole map, including both edges.
fn road_lines(rng: &mut Rng, n: i32) -> Vec<i32> {
    let last = n - 2;
    let mut v = vec![0];
    let mut p = 0;
    // `remaining` is the width of the block between road `p` and the last road.
    loop {
        let remaining = last - (p + 2);
        if remaining < 14 {
            break;
        }
        // Leave at least a 6-tile block before the last road.
        let gap = rng.range(6, (remaining - 8).min(10) + 1);
        p += 2 + gap;
        v.push(p);
    }
    v.push(last);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roads_span_the_map_with_reasonable_blocks() {
        for seed in 0..20 {
            let w = World::generate(seed, DEFAULT_SIZE);
            for roads in [&w.vroads, &w.hroads] {
                assert_eq!(roads[0], 0);
                assert_eq!(*roads.last().unwrap(), DEFAULT_SIZE - 2);
                for pair in roads.windows(2) {
                    let block = pair[1] - pair[0] - 2;
                    assert!((6..=13).contains(&block), "seed {seed}: block width {block}");
                }
            }
        }
    }

    #[test]
    fn every_road_tile_has_a_lane() {
        let w = World::generate(3, DEFAULT_SIZE);
        for j in 0..w.h {
            for i in 0..w.w {
                if w.tile(i, j).is_road() {
                    assert!((0..4).any(|d| w.lane_ok(i, j, d)), "tile {i},{j} has no lane");
                }
            }
        }
    }

    #[test]
    fn save_load_roundtrip() {
        let w = World::generate(42, 64);
        let text = w.to_text();
        let back = World::from_text(&text).expect("parse");
        assert_eq!(back.tiles, w.tiles);
        assert_eq!(back.vroads, w.vroads);
        assert_eq!(back.hroads, w.hroads);
        assert_eq!(back.buildings.len(), w.buildings.len());
        assert_eq!(back.props.len(), w.props.len());
        assert_eq!(back.to_text(), text, "text form is stable");
    }

    #[test]
    fn districts_have_all_seasons_and_winter_holds_the_tree() {
        for seed in [1, 2, 3] {
            let w = World::generate(seed, DEFAULT_SIZE);
            let side = w.size_m().x;
            let mut seen = Vec::new();
            for j in 0..40 {
                for i in 0..40 {
                    let s = w.season_at(side * (i as f32 + 0.5) / 40.0, side * (j as f32 + 0.5) / 40.0);
                    if !seen.contains(&s) {
                        seen.push(s);
                    }
                }
            }
            assert_eq!(seen.len(), 4, "seed {seed}: seasons {seen:?}");
            let tree = w.props.iter().find(|p| p.kind == PropKind::XmasTree).unwrap();
            assert_eq!(w.season_at(tree.x, tree.z), Season::Winter);
            for p in w.props.iter().filter(|p| p.kind == PropKind::Snowman) {
                assert_eq!(w.season_at(p.x, p.z), Season::Winter, "seed {seed}: snowman in summer");
            }
        }
    }

    #[test]
    fn countryside_has_forest_fields_and_water_without_cutting_roads() {
        for seed in [4, 5, 6] {
            let w = World::generate(seed, DEFAULT_SIZE);
            let count = |t: Tile| w.tiles.iter().filter(|&&x| x == t).count();
            assert!(count(Tile::Forest) > 100, "seed {seed}: forest {}", count(Tile::Forest));
            assert!(count(Tile::Field) > 100, "seed {seed}: fields {}", count(Tile::Field));
            assert!(count(Tile::Water) > 150, "seed {seed}: water {}", count(Tile::Water));
            // The river goes under bridges. Only the sea takes roads away, and
            // then the whole piece between two crossings.
            let coast = Coast::new(seed, DEFAULT_SIZE);
            let check = |tiles: Vec<(i32, i32)>| {
                // Without the two crossings, which other roads may keep.
                let inner = &tiles[4..tiles.len() - 4];
                let roads = inner.iter().filter(|t| w.tile(t.0, t.1).is_road()).count();
                let sea = tiles.iter().any(|t| coast.reach(t.0, t.1) > -1.0);
                assert_eq!(roads, if sea { 0 } else { inner.len() }, "seed {seed}: {tiles:?}");
            };
            for v in w.vroads.windows(2) {
                for &z in &w.hroads {
                    check((v[0]..v[1] + 2).flat_map(|i| [(i, z), (i, z + 1)]).collect());
                }
            }
            for h in w.hroads.windows(2) {
                for &x in &w.vroads {
                    check((h[0]..h[1] + 2).flat_map(|j| [(x, j), (x + 1, j)]).collect());
                }
            }
            // Nothing stands in the water.
            for b in &w.buildings {
                assert!((b.z0..b.z1).all(|j| (b.x0..b.x1).all(|i| w.tile(i, j) == Tile::Building)));
            }
            for p in &w.props {
                assert_ne!(
                    w.tile((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32),
                    Tile::Water
                );
            }
        }
    }

    #[test]
    fn water_blocks_cars_and_people() {
        let w = World::generate(7, DEFAULT_SIZE);
        let k = w.tiles.iter().position(|&t| t == Tile::Water).unwrap() as i32;
        let (i, j) = (k % w.w, k / w.w);
        let c = v2((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE);
        assert!(w.circle_blocked(c.x, c.z, 0.4));
        assert!(!w.ped_walkable(i, j));
    }

    #[test]
    fn old_maps_load_as_an_all_winter_city() {
        let text = World::generate(11, 48).to_text();
        let old: String = text
            .replacen(FILE_MAGIC, FILE_MAGIC_V1, 1)
            .lines()
            .filter(|l| !l.starts_with("districts"))
            .map(|l| format!("{l}\n"))
            .collect();
        let w = World::from_text(&old).expect("v1 map loads");
        for k in 0..20 {
            assert_eq!(w.season_at(k as f32 * 9.0, 100.0 - k as f32 * 4.0), Season::Winter);
        }
        let back = World::from_text(&text).unwrap();
        assert_eq!(back.districts, World::from_text(&text).unwrap().districts);
        assert_eq!(back.districts.len(), 4);
    }

    #[test]
    fn rejects_garbage() {
        assert!(World::from_text("hello").is_err());
        let mut t = World::generate(1, 40).to_text();
        t = t.replacen("map\n", "map\n?", 1);
        assert!(World::from_text(&t).is_err());
    }

    #[test]
    fn has_buildings_lamps_and_a_christmas_tree() {
        let w = World::generate(9, DEFAULT_SIZE);
        assert!(w.buildings.len() > 50);
        assert!(w.props.iter().filter(|p| p.kind == PropKind::Lamp).count() > 50);
        assert_eq!(w.props.iter().filter(|p| p.kind == PropKind::XmasTree).count(), 1);
    }

    #[test]
    fn broken_props_stop_blocking() {
        let mut w = World::generate(5, DEFAULT_SIZE);
        let pi = w
            .props
            .iter()
            .position(|p| p.kind == PropKind::Lamp && p.x > 1.0 && p.z > 1.0)
            .unwrap();
        let (x, z) = (w.props[pi].x, w.props[pi].z);
        assert_eq!(w.prop_hit(x, z, 0.1), Some(pi));
        assert!(!w.damage_prop(pi, 1.0));
        assert!(w.damage_prop(pi, 10.0));
        assert_eq!(w.prop_hit(x, z, 0.1), None);
        let tree = w.props.iter().position(|p| p.kind == PropKind::Tree).unwrap();
        assert!(!w.damage_prop(tree, 100.0), "trees are indestructible");
    }

    #[test]
    fn new_cities_have_a_coast_and_connected_roads() {
        for seed in [1, 2, 3, 21, 77, 1234] {
            let w = World::generate(seed, DEFAULT_SIZE);
            let count = |t: Tile| w.tiles.iter().filter(|&&x| x == t).count();
            let (sea, sand) = (count(Tile::Water), count(Tile::Sand));
            assert!(sea > 700 && sand > 150, "seed {seed}: {sea} water, {sand} sand");
            assert!(sea < w.tiles.len() / 4, "seed {seed}: too much water");
            // The sea goes on beyond the edge of the map.
            assert!((0..w.w).any(|k| w.tile(k, -5) == Tile::Water
                || w.tile(-5, k) == Tile::Water
                || w.tile(k, w.h + 5) == Tile::Water
                || w.tile(w.w + 5, k) == Tile::Water));
            // Every road can be reached from every other one.
            let roads: Vec<(i32, i32)> = (0..w.h)
                .flat_map(|j| (0..w.w).map(move |i| (i, j)))
                .filter(|&(i, j)| w.tile(i, j).is_road())
                .collect();
            let mut seen = std::collections::HashSet::from([roads[roads.len() / 2]]);
            let mut todo = vec![roads[roads.len() / 2]];
            while let Some((i, j)) = todo.pop() {
                for (dx, dz) in DIRS {
                    let n = (i + dx, j + dz);
                    if w.tile(n.0, n.1).is_road() && seen.insert(n) {
                        todo.push(n);
                    }
                }
            }
            assert_eq!(seen.len(), roads.len(), "seed {seed}: some roads are cut off");
            // Nothing stands in the water or on the beach.
            for b in &w.buildings {
                assert_eq!(w.tile(b.x0, b.z0), Tile::Building);
            }
            let back = World::from_text(&w.to_text()).unwrap();
            assert!(back.tiles == w.tiles && back.buildings.len() == w.buildings.len());
        }
    }

    #[test]
    fn buildings_block_and_roads_do_not() {
        let w = World::generate(5, DEFAULT_SIZE);
        let b = &w.buildings[0];
        let cx = (b.x0 + b.x1) as f32 * 0.5 * TILE;
        let cz = (b.z0 + b.z1) as f32 * 0.5 * TILE;
        assert!(w.circle_blocked(cx, cz, 0.5));
        // Middle of a road lane, away from intersections and lamps.
        let (i, j) = (0..w.h)
            .flat_map(|j| (2..w.w).map(move |i| (i, j)))
            .find(|&(i, j)| (-2..3).all(|k| w.tile(i + k, j) == Tile::RoadH))
            .unwrap();
        let (x, z) = ((i as f32 + 0.5) * TILE, (j as f32 + 0.5) * TILE);
        assert!(!w.circle_blocked(x, z, 0.9));
        assert!(w.circle_blocked(-1.0, z, 0.5), "map edge blocks");
    }
}
