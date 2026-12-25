//! The minimap: north is up, the player in the middle. It is drawn into small
//! pixels that the terminal shows as half blocks and the 3D window as a
//! picture.

use crate::game::Game;
use crate::math::*;
use crate::term::{Glyph, TextLayer};
use crate::world::*;

#[derive(Clone, Copy)]
pub struct Dot {
    pub col: [u8; 3],
    /// Used when colours are not available.
    pub ch: char,
}

const PLAYER: Dot = Dot {
    col: [255, 220, 60],
    ch: '@',
};

fn tile_dot(w: &World, p: V2) -> Dot {
    let (i, j) = ((p.x / TILE).floor() as i32, (p.z / TILE).floor() as i32);
    if !w.in_bounds(i, j) && w.tile(i, j) == Tile::Ground {
        return Dot {
            col: [30, 44, 40],
            ch: ' ',
        };
    }
    let season = w.season_at(p.x, p.z);
    let open = match season {
        Season::Winter => [168, 178, 196],
        Season::Spring => [96, 140, 74],
        Season::Summer => [70, 116, 52],
        Season::Autumn => [150, 106, 48],
    };
    let (col, ch) = match w.tile(i, j) {
        t if t.is_road() => ([58, 62, 74], ' '),
        Tile::Building if w.building_at(i, j).is_some_and(|b| w.razed[b]) => ([84, 80, 78], ';'),
        Tile::Building => ([122, 96, 88], '#'),
        Tile::Water if season == Season::Winter => ([128, 176, 214], '~'),
        Tile::Water => ([44, 92, 150], '~'),
        Tile::Sand => ([206, 186, 136], ':'),
        Tile::Sidewalk | Tile::Plaza => ([128, 132, 144], '.'),
        Tile::Forest => (open.map(|c| (c as u32 * 7 / 10) as u8), '%'),
        Tile::Field => ([open[0], open[1], open[2] / 2 + 30], ':'),
        _ => (open, '.'),
    };
    Dot { col, ch }
}

/// `n` x `n` dots, each `scale` metres wide.
pub fn draw(g: &Game, n: usize, scale: f32) -> Vec<Dot> {
    let c = g.player_pos();
    let half = n as f32 * 0.5;
    let mut out: Vec<Dot> = (0..n * n)
        .map(|k| {
            let d = v2((k % n) as f32 + 0.5 - half, (k / n) as f32 + 0.5 - half) * scale;
            let p = c + d;
            let mut dot = tile_dot(&g.world, p);
            // Hills: slopes facing north-west are lit, the others shaded.
            let slope = g.world.height(p.x + 5.0, p.z + 5.0) - g.world.height(p.x - 5.0, p.z - 5.0);
            let k = 1.0 + clamp(slope * 0.16, -0.35, 0.35);
            dot.col = dot.col.map(|x| (x as f32 * k).min(255.0) as u8);
            dot
        })
        .collect();
    // Markers are at least one dot and about 7 m across.
    let r = (3.5 / scale).max(0.5);
    let mut mark = |p: V2, dot: Dot, keep_visible: bool| {
        let mut q = (p - c) * (1.0 / scale);
        if keep_visible {
            // Things outside the map are shown at its edge.
            let m = half - r;
            q = v2(clamp(q.x, -m, m), clamp(q.z, -m, m));
        }
        let (x, z) = (q.x + half, q.z + half);
        for j in (z - r).round() as i32..((z + r).round() as i32).max((z - r).round() as i32 + 1) {
            for i in (x - r).round() as i32..((x + r).round() as i32).max((x - r).round() as i32 + 1) {
                if i >= 0 && j >= 0 && (i as usize) < n && (j as usize) < n {
                    out[j as usize * n + i as usize] = dot;
                }
            }
        }
    };
    let dot = |col, ch| Dot { col, ch };
    if let Some(t) = g.world.props.iter().find(|p| p.kind == PropKind::XmasTree) {
        mark(v2(t.x, t.z), dot([40, 190, 80], '*'), false);
    }
    let alarm = g.police.wanted > 0.0;
    let blink = (g.t * 6.0) as i32 % 2 == 0;
    for a in g.ai.iter().filter(|a| !a.wrecked) {
        if a.police && alarm {
            mark(
                a.pos(),
                dot(if blink { [255, 50, 40] } else { [70, 110, 255] }, 'P'),
                false,
            );
        } else {
            mark(a.pos(), dot([214, 214, 220], 'o'), false);
        }
    }
    for p in g.peds.iter().filter(|p| p.officer && alarm && p.down <= 0.0) {
        mark(p.pos, dot([70, 110, 255], 'p'), false);
    }
    if !g.in_car {
        mark(g.car.pos, dot([230, 50, 40], 'C'), true);
    }
    let f = V2::from_yaw(if g.in_car { g.car.yaw } else { g.me.yaw });
    if n < 48 {
        // Few dots: a mark and a short line towards the heading.
        mark(c, PLAYER, false);
        let tip = v2(half, half) + f * (r * 2.4);
        out[tip.z as usize * n + tip.x as usize] = dot(PLAYER.col, '\'');
        return out;
    }
    // A pointed arrow with a dark outline.
    let len = n as f32 * 0.055;
    for (grow, d) in [(1.5, dot([20, 20, 28], ' ')), (0.0, PLAYER)] {
        for (k, o) in out.iter_mut().enumerate() {
            let q = v2((k % n) as f32 + 0.5 - half, (k / n) as f32 + 0.5 - half);
            let (a, b) = (q.dot(f), q.dot(f.right()).abs());
            if a > -len - grow && b * 2.2 < len - a + grow * 2.4 {
                *o = d;
            }
        }
    }
    out
}

/// Put the map into the top right corner of a character grid.
pub fn text(g: &Game, cols: usize, rows: usize, mono: bool) -> Option<TextLayer> {
    let n = (cols / 5).min(rows).clamp(14, 32) & !1;
    if cols < 60 || rows < 20 {
        return None; // no room to spare
    }
    let dots = draw(g, n, 200.0 / n as f32);
    let mut layer = TextLayer::new(cols, rows);
    let x0 = cols - n - 1;
    for r in 0..n / 2 {
        for c in 0..n {
            let (a, b) = (dots[2 * r * n + c], dots[(2 * r + 1) * n + c]);
            let glyph = if mono {
                // A marker in either half wins over the ground.
                let ch = if b.ch.is_alphabetic() || b.ch == '@' {
                    b.ch
                } else {
                    a.ch
                };
                Glyph { ch, fg: None, bg: None }
            } else {
                Glyph {
                    ch: '▀',
                    fg: Some(a.col),
                    bg: Some(b.col),
                }
            };
            layer.put(x0 + c, r, glyph);
        }
    }
    Some(layer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_player_is_in_the_middle_and_the_map_in_the_corner() {
        let g = Game::new(World::generate(3, 64), 3);
        let d = draw(&g, 20, 8.0);
        assert_eq!(d[10 * 20 + 10].col, PLAYER.col);
        let l = text(&g, 120, 40, true).unwrap();
        assert!(l.cells[0].is_none() && l.cells[118].is_some());
        assert!(l.cells.iter().flatten().any(|c| c.ch == '@'));
        assert!(text(&g, 40, 12, false).is_none(), "too small a screen");
    }
}
