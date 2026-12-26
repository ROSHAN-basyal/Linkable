//! Random steps for the tests that can be repeated.

/// A small repeatable random number generator (SplitMix64), so that a failing case can be run again.
pub(crate) struct Random(u64);

impl Random {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    /// A number from 0 up to, but not including, `end`; 0 when `end` is 0.
    pub(crate) fn below(&mut self, end: usize) -> usize {
        if end == 0 { 0 } else { (self.next() % end as u64) as usize }
    }

    pub(crate) fn pick<'a, T: ?Sized>(&mut self, list: &[&'a T]) -> &'a T {
        list[self.below(list.len())]
    }
}

/// Runs `check` on random steps, many times. When it fails, leaves out steps as long as it still does,
/// and shows the shortest way there.
///
/// `LINKABLE_FUZZ=50 cargo test` looks 50 times as long as an ordinary run, and `LINKABLE_SEED=7`
/// looks only at that one.
pub(crate) fn check_random<T: std::fmt::Debug>(
    rounds: u64,
    generate: impl Fn(&mut Random) -> Vec<T>,
    check: impl Fn(&[&T]),
) {
    let number = |name: &str| std::env::var(name).ok().and_then(|number| number.parse::<u64>().ok());
    let seeds = match number("LINKABLE_SEED") {
        Some(seed) => seed..seed + 1,
        None => 0..rounds * number("LINKABLE_FUZZ").unwrap_or(1),
    };
    let fails = |steps: &[&T]| std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| check(steps))).is_err();
    for seed in seeds {
        let steps = generate(&mut Random::new(seed));
        let mut steps: Vec<&T> = steps.iter().collect();
        if !fails(&steps) {
            continue;
        }
        std::panic::set_hook(Box::new(|_| ()));
        let mut size = steps.len() / 2;
        while size > 0 {
            let mut start = 0;
            while start < steps.len() {
                let end = (start + size).min(steps.len());
                let shorter = [&steps[..start], &steps[end..]].concat();
                if fails(&shorter) {
                    steps = shorter;
                } else {
                    start = end;
                }
            }
            size /= 2;
        }
        drop(std::panic::take_hook());
        println!("seed {seed}, shortest: {steps:?}");
        check(&steps);
        panic!("seed {seed} fails only sometimes");
    }
}
