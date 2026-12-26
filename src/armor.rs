//! ProjectE's matter armour: how much of a hit each worn piece takes
//! (`PEArmor`, `DMArmor`, `RMArmor`, `GemArmorBase`, `PlayerEvents.onLivingDamaged`).

/// Where a piece is worn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Feet,
    Legs,
    Chest,
    Head,
}

impl Place {
    const ALL: [Self; 4] = [Self::Feet, Self::Legs, Self::Chest, Self::Head];

    pub fn from_slot(slot: &str) -> Option<Self> {
        Some(match slot {
            "feet" => Self::Feet,
            "legs" => Self::Legs,
            "chest" => Self::Chest,
            "head" => Self::Head,
            _ => return None,
        })
    }

    /// The bits of the pieces worn there.
    pub fn bits(self) -> u16 {
        0x111 << self as u8
    }

    /// Its share of the full set (`getPieceEffectiveness`).
    fn share(self) -> f32 {
        match self {
            Self::Feet | Self::Head => 0.2,
            Self::Legs | Self::Chest => 0.3,
        }
    }
}

/// What a piece is made of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matter {
    Dark,
    Red,
    Gem,
}

/// A matter armour piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub place: Place,
    pub matter: Matter,
}

impl Piece {
    fn all() -> impl Iterator<Item = Piece> {
        [Matter::Dark, Matter::Red, Matter::Gem]
            .into_iter()
            .flat_map(|matter| {
                Place::ALL
                    .into_iter()
                    .map(move |place| Piece { place, matter })
            })
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let name = id.strip_prefix("transmuta:")?;
        let (made_of, name) = name.split_once('_')?;
        let matter = match made_of {
            "dm" => Matter::Dark,
            "rm" => Matter::Red,
            "gem" => Matter::Gem,
            _ => return None,
        };
        let place = match name {
            "boots" => Place::Feet,
            "leggings" => Place::Legs,
            "chestplate" => Place::Chest,
            "helmet" => Place::Head,
            _ => return None,
        };
        Some(Piece { place, matter })
    }

    /// Its bit in a set of worn pieces.
    pub fn bit(self) -> u16 {
        1 << (self.place as u8 + 4 * self.matter as u8)
    }

    /// What a full set of its matter takes off (`getFullSetBaseReduction`).
    fn set(self) -> f32 {
        if self.matter == Matter::Dark {
            0.8
        } else {
            0.9
        }
    }

    /// The most it can take off a hit, before its share (`getMaxDamageAbsorb`).
    fn most(self, hit: Hit) -> f32 {
        let pick = |dark: f32, red: f32, gem: f32| match self.matter {
            Matter::Dark => dark,
            Matter::Red => red,
            Matter::Gem => gem,
        };
        if hit.explosion {
            pick(350.0, 500.0, 750.0)
        } else if (self.place == Place::Feet && hit.fall)
            || (self.place == Place::Head && hit.drowning)
        {
            pick(5.0, 10.0, 15.0) / self.place.share()
        } else if hit.bypasses_armor {
            0.0
        } else {
            match self.place {
                Place::Feet | Place::Head => pick(100.0, 250.0, 400.0),
                Place::Legs | Place::Chest => pick(150.0, 350.0, 500.0),
            }
        }
    }
}

/// The damage type tags the armour looks at.
#[derive(Clone, Copy, Debug, Default)]
pub struct Hit {
    pub explosion: bool,
    pub fall: bool,
    pub drowning: bool,
    pub bypasses_armor: bool,
}

/// What the worn pieces take off a hit of `damage`.
pub fn absorbed(worn: u16, hit: Hit, damage: f32) -> f32 {
    let (mut percent, mut most) = (0.0, 0.0);
    for piece in Piece::all() {
        let limit = piece.most(hit);
        if worn & piece.bit() != 0 && limit > 0.0 {
            percent += piece.set() * piece.place.share();
            most += limit * piece.place.share();
        }
    }
    (damage * percent).min(most)
}

/// The damage left once the pieces took their part, beside vanilla's armour and before
/// enchantments and effects: `armor` is what vanilla's armour took, `after_armor` what it
/// left and `now` what is left after the rest.
pub fn left(worn: u16, hit: Hit, armor: f32, after_armor: f32, now: f32) -> f32 {
    if after_armor <= 0.0 {
        return now;
    }
    let taken = absorbed(worn, hit, after_armor + armor);
    now * ((after_armor - taken).max(0.0) / after_armor)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SET: u16 = 15;

    #[test]
    fn a_full_set_takes_eighty_percent() {
        assert!((absorbed(SET, Hit::default(), 10.0) - 8.0).abs() < 1e-4);
        assert!((absorbed(0b1000, Hit::default(), 10.0) - 1.6).abs() < 1e-4);
        assert_eq!(absorbed(0, Hit::default(), 10.0), 0.0);
        // At most 100 or 150 a piece, by its share: 20 + 45 + 45 + 20.
        assert!((absorbed(SET, Hit::default(), 1000.0) - 130.0).abs() < 1e-3);
    }

    #[test]
    fn only_boots_soften_falls_and_only_the_helmet_drowning() {
        let fall = Hit {
            fall: true,
            bypasses_armor: true,
            ..Hit::default()
        };
        assert!((absorbed(SET, fall, 20.0) - 3.2).abs() < 1e-4);
        assert!((absorbed(SET, fall, 100.0) - 5.0).abs() < 1e-4);
        assert_eq!(absorbed(SET & !0b0001, fall, 20.0), 0.0);
        let drown = Hit {
            drowning: true,
            bypasses_armor: true,
            ..Hit::default()
        };
        assert!((absorbed(SET, drown, 2.0) - 0.32).abs() < 1e-4);
        let magic = Hit {
            bypasses_armor: true,
            ..Hit::default()
        };
        assert_eq!(absorbed(SET, magic, 20.0), 0.0);
    }

    #[test]
    fn the_set_adds_to_vanilla_armour() {
        // 10 damage, vanilla's armour took 7: the set takes 8 more, nothing is left.
        assert_eq!(left(SET, Hit::default(), 7.0, 3.0, 3.0), 0.0);
        // 10 damage, 1 taken by armour, half of the rest by Resistance: (10 - 1 - 8) / 2.
        assert!((left(SET, Hit::default(), 1.0, 9.0, 4.5) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn a_red_set_takes_ninety_percent() {
        assert!((absorbed(0xF0, Hit::default(), 10.0) - 9.0).abs() < 1e-4);
        // At most 250 or 350 a piece, by its share: 50 + 105 + 105 + 50.
        assert!((absorbed(0xF0, Hit::default(), 1000.0) - 310.0).abs() < 1e-3);
        let helmet = Piece::from_id("transmuta:rm_helmet").unwrap();
        assert_eq!(helmet.bit(), 0x80);
        assert_eq!(helmet.place.bits(), 0x888);
        // A red helmet over three dark pieces.
        assert!((absorbed(0x87, Hit::default(), 10.0) - 8.2).abs() < 1e-4);
    }

    #[test]
    fn a_gem_set_takes_ninety_percent_of_harder_hits() {
        assert!((absorbed(0xF00, Hit::default(), 10.0) - 9.0).abs() < 1e-4);
        // At most 400 or 500 a piece, by its share: 80 + 150 + 150 + 80.
        assert!((absorbed(0xF00, Hit::default(), 1000.0) - 460.0).abs() < 1e-3);
        let boots = Piece::from_id("transmuta:gem_boots").unwrap();
        assert_eq!(boots.bit(), 0x100);
        // The gem of the same first letters is no armour.
        assert_eq!(Piece::from_id("transmuta:gem_of_eternal_density"), None);
    }
}
