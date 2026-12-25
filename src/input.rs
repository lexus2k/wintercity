//! Keyboard state. Most terminals only send key *presses* (plus auto-repeat),
//! never releases, so unless the terminal supports the kitty keyboard
//! protocol a key counts as held for a short while after each press.

/// Keys that act while held.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hold {
    Up = 0,
    Down,
    Left,
    Right,
    Space,
}

/// One-shot commands.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    EnterExit,
    ToggleView,
    ToggleNight,
    RotateCamera,
    ZoomIn,
    ZoomOut,
    Fire,
    NextWeapon,
    Weapon(usize),
    /// Switch how pixels are drawn as characters (handled by the main loop).
    CycleCharset,
    Horn,
    Quit,
}

/// How long a key stays "held" after its first press: long enough to bridge
/// the terminal's auto-repeat delay.
const FIRST_WINDOW: f64 = 0.55;
/// After an auto-repeat event, the key is held until the next one is due.
const REPEAT_WINDOW: f64 = 0.13;

pub struct Input {
    /// True when the terminal reports key releases.
    pub enhanced: bool,
    until: [f64; 5],
    down: [bool; 5],
}

impl Input {
    pub fn new(enhanced: bool) -> Input {
        Input {
            enhanced,
            until: [0.0; 5],
            down: [false; 5],
        }
    }

    pub fn press(&mut self, k: Hold, now: f64) {
        let i = k as usize;
        if self.enhanced {
            self.down[i] = true;
        } else if self.until[i] > now {
            self.until[i] = now + REPEAT_WINDOW;
        } else {
            self.until[i] = now + FIRST_WINDOW;
        }
    }

    pub fn release(&mut self, k: Hold) {
        let i = k as usize;
        self.down[i] = false;
        self.until[i] = 0.0;
    }

    pub fn held(&self, k: Hold, now: f64) -> bool {
        let i = k as usize;
        if self.enhanced {
            self.down[i]
        } else {
            self.until[i] > now
        }
    }
}

/// Snapshot of held keys for one simulation step.
#[derive(Clone, Copy, Default, Debug)]
pub struct Controls {
    pub up: bool,
    pub down: bool,
    pub left: bool,
    pub right: bool,
    pub space: bool,
}

impl Controls {
    pub fn read(input: &Input, now: f64) -> Controls {
        Controls {
            up: input.held(Hold::Up, now),
            down: input.held(Hold::Down, now),
            left: input.held(Hold::Left, now),
            right: input.held(Hold::Right, now),
            space: input.held(Hold::Space, now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_hold_bridges_repeat_delay_then_expires() {
        let mut i = Input::new(false);
        i.press(Hold::Up, 10.0);
        assert!(i.held(Hold::Up, 10.4), "still held during the repeat delay");
        i.press(Hold::Up, 10.5); // first auto-repeat
        assert!(i.held(Hold::Up, 10.6));
        assert!(!i.held(Hold::Up, 10.7), "released soon after repeats stop");
    }

    #[test]
    fn enhanced_mode_uses_releases() {
        let mut i = Input::new(true);
        i.press(Hold::Left, 0.0);
        assert!(i.held(Hold::Left, 100.0));
        i.release(Hold::Left);
        assert!(!i.held(Hold::Left, 0.0));
    }
}
