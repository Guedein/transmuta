//! The player's EMC in a corner of the screen, and what it gains or loses each second.

use std::sync::Mutex;

use mod_api::*;

use super::{CLIENT_KNOWLEDGE, settings, table};

const LAYER: &str = "transmuta:emc_display";
/// How far from the edges, and how high a line of text is.
const EDGE: f32 = 4.0;
const LINE: f32 = 9.0;

static SHOWN: Mutex<Counter> = Mutex::new(Counter {
    emc: None,
    change: [0; 2],
});

struct Counter {
    emc: Option<u128>,
    /// What the last two seconds changed.
    change: [i128; 2],
}

impl Counter {
    /// A second went by.
    fn second(&mut self, now: u128) {
        let signed = |emc: u128| i128::try_from(emc).unwrap_or(i128::MAX);
        if let Some(before) = self.emc {
            self.change = [signed(now) - signed(before), self.change[0]];
        }
        self.emc = Some(now);
    }

    fn each_second(&self) -> i128 {
        self.change[0].saturating_add(self.change[1]) / 2
    }
}

pub fn layer() -> GuiLayer {
    GuiLayer {
        id: LAYER.into(),
        placement: GuiLayerPlacement::AboveAll,
    }
}

pub fn client_tick(tick: u32) {
    if !tick.is_multiple_of(20) {
        return;
    }
    let now = CLIENT_KNOWLEDGE
        .read()
        .ok()
        .and_then(|known| known.as_ref().map(|known| known.emc));
    if let (Some(now), Ok(mut shown)) = (now, SHOWN.lock()) {
        shown.second(now);
    }
}

pub fn forget() {
    if let Ok(mut shown) = SHOWN.lock() {
        *shown = Counter {
            emc: None,
            change: [0; 2],
        };
    }
}

pub fn draw(host: &dyn ClientHost, event: &mut GuiLayerDrawEvent<'_>) {
    if event.layer != LAYER || !settings::on(host, settings::EMC_DISPLAY) {
        return;
    }
    let Ok(shown) = SHOWN.lock() else {
        return;
    };
    let Some(emc) = shown.emc else {
        return;
    };
    let change = shown.each_second();
    drop(shown);
    let words = format!("EMC: {}", table::emc_words(host, emc));
    let gain = (change != 0).then(|| {
        let (sign, color) = if change > 0 {
            ('+', 0xFF55_FF55)
        } else {
            ('-', 0xFFFF_5555)
        };
        let amount = table::emc_words(host, change.unsigned_abs());
        (format!(" {sign}{amount}/s"), color)
    });
    let wide = event.draw.text_width(&words);
    let gain_wide = gain
        .as_ref()
        .map_or(0.0, |(gain, _)| event.draw.text_width(gain));
    let [x, y] = place(
        settings::display_corner(host),
        event.draw.size(),
        wide + gain_wide,
    );
    event.draw.text(&words, [x, y], 0xFFFF_FFFF, true);
    if let Some((gain, color)) = gain {
        event.draw.text(&gain, [x + wide, y], color, true);
    }
}

/// Where the line starts: corner 0 is top left, 1 top right, 2 bottom left, 3 bottom right.
fn place(corner: usize, [width, height]: [f32; 2], wide: f32) -> [f32; 2] {
    let x = if corner.is_multiple_of(2) {
        EDGE
    } else {
        width - wide - EDGE
    };
    let y = if corner < 2 {
        EDGE
    } else {
        height - LINE - EDGE
    };
    [x, y]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gain_is_that_of_the_last_two_seconds() {
        let mut counter = Counter {
            emc: None,
            change: [0; 2],
        };
        // Joining a world is no gain.
        counter.second(1_000);
        assert_eq!(counter.each_second(), 0);
        counter.second(1_100);
        counter.second(1_300);
        assert_eq!(counter.each_second(), 150);
        counter.second(300);
        assert_eq!(counter.each_second(), -400);
        counter.second(300);
        counter.second(300);
        assert_eq!(counter.each_second(), 0);
    }

    #[test]
    fn each_corner_keeps_the_line_on_the_screen() {
        let places: Vec<_> = (0..4).map(|n| place(n, [400.0, 200.0], 60.0)).collect();
        assert_eq!(
            places,
            [[4.0, 4.0], [336.0, 4.0], [4.0, 187.0], [336.0, 187.0]]
        );
    }
}
