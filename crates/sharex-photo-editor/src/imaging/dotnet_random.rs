//! .NET's `System.Random` created with a seed (`Net5CompatSeedImpl`, Knuth's subtractive generator), which the C#
//! filters use for their noise, cells and tile offsets. The same seed gives the same numbers as in C#, so a filter
//! with a seed gives the same pixels.

/// `new Random(seed)`.
#[derive(Clone, Debug)]
pub struct DotnetRandom {
    seed_array: [i32; 56],
    inext: usize,
    inextp: usize,
}

const MSEED: i32 = 161_803_398;

impl DotnetRandom {
    pub fn new(seed: i32) -> Self {
        let mut seed_array = [0i32; 56];
        let subtraction = if seed == i32::MIN { i32::MAX } else { seed.abs() };
        let mut mj = MSEED - subtraction;
        seed_array[55] = mj;
        let mut mk = 1i32;
        let mut ii = 0usize;
        for _ in 1..55 {
            ii += 21;
            if ii >= 55 {
                ii -= 55;
            }
            seed_array[ii] = mk;
            mk = mj - mk;
            if mk < 0 {
                mk += i32::MAX;
            }
            mj = seed_array[ii];
        }
        for _ in 1..5 {
            for i in 1..56 {
                let mut n = i + 30;
                if n >= 55 {
                    n -= 55;
                }
                seed_array[i] = seed_array[i].wrapping_sub(seed_array[1 + n]);
                if seed_array[i] < 0 {
                    seed_array[i] += i32::MAX;
                }
            }
        }
        Self { seed_array, inext: 0, inextp: 21 }
    }

    fn internal_sample(&mut self) -> i32 {
        let mut inext = self.inext + 1;
        if inext >= 56 {
            inext = 1;
        }
        let mut inextp = self.inextp + 1;
        if inextp >= 56 {
            inextp = 1;
        }
        let mut value = self.seed_array[inext].wrapping_sub(self.seed_array[inextp]);
        if value == i32::MAX {
            value -= 1;
        }
        if value < 0 {
            value += i32::MAX;
        }
        self.seed_array[inext] = value;
        self.inext = inext;
        self.inextp = inextp;
        value
    }

    /// `Sample`: a double in 0..1.
    fn sample(&mut self) -> f64 {
        self.internal_sample() as f64 * (1.0 / i32::MAX as f64)
    }

    /// `Next(maxValue)`: 0 to `max_value - 1`.
    pub fn next_below(&mut self, max_value: i32) -> i32 {
        (self.sample() * max_value as f64) as i32
    }

    /// `Next(minValue, maxValue)`: `min_value` to `max_value - 1`.
    pub fn next_range(&mut self, min_value: i32, max_value: i32) -> i32 {
        let range = max_value as i64 - min_value as i64;
        if range <= i32::MAX as i64 {
            return (self.sample() * range as f64) as i32 + min_value;
        }
        // `GetSampleForLargeRange`: two samples make a wider number.
        let mut result = self.internal_sample();
        if self.internal_sample() % 2 == 0 {
            result = -result;
        }
        let d = (result as f64 + (i32::MAX as f64 - 1.0)) / (2.0 * i32::MAX as f64 - 1.0);
        ((d * range as f64) as i64 + min_value as i64) as i32
    }

    /// `NextSingle()`: a float in 0..1. A sample that rounds up to 1 is drawn again, as .NET does.
    pub fn next_single(&mut self) -> f32 {
        loop {
            let f = self.sample() as f32;
            if f < 1.0 {
                return f;
            }
        }
    }
}
