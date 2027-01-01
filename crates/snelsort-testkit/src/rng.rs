//! The seeded random generator of every random check (rule 12 of `docs/design-rules.md`).

/// A SplitMix64 generator. One seed gives one sequence, so a failed random check repeats with the
/// reported seed.
#[derive(Clone, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    /// `new` returns the generator of `seed`.
    #[must_use]
    pub fn new(seed: u64) -> Rng {
        Rng { state: seed }
    }

    /// `next_u64` returns the next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// `below` returns a drawn number less than `bound`. A bound of 0 returns 0 without a draw,
    /// so the sequence of the generator stays.
    pub fn below(&mut self, bound: usize) -> usize {
        match bound {
            0 => 0,
            _ => (self.next_u64() % bound as u64) as usize,
        }
    }

    /// `chance` returns true for `percent` of the draws.
    pub fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % 100 < percent
    }

    /// `pick` returns a drawn item of `choices`.
    ///
    /// # Panics
    ///
    /// An empty `choices`.
    pub fn pick<'a, T>(&mut self, choices: &'a [T]) -> &'a T {
        &choices[self.below(choices.len())]
    }
}

#[cfg(test)]
mod tests {
    use super::Rng;

    #[test]
    fn a_bound_of_zero_takes_no_draw() {
        let (mut quiet, mut steady) = (Rng::new(7), Rng::new(7));
        assert_eq!(quiet.below(0), 0);
        assert_eq!(quiet.next_u64(), steady.next_u64());
    }

    #[test]
    fn a_draw_stays_below_the_bound_and_a_chance_near_the_percent() {
        let mut rng = Rng::new(0x1234);
        let choices = [1_u8, 2, 3];
        for _ in 0..1_000 {
            assert!(rng.below(4) < 4);
            assert!(choices.contains(rng.pick(&choices)));
        }
        let yes = (0..10_000).filter(|_| rng.chance(25)).count();
        assert!((1_500..3_500).contains(&yes), "{yes} of 10,000 draws");
    }
}
