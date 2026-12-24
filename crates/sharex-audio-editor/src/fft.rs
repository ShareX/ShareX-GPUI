//! The fast Fourier transform, of sizes that are powers of two.

/// Takes sound apart into its frequencies, and puts it together again. The real and the imaginary part can be the two
/// channels of a stereo sound.
pub struct Fft {
    /// Where each sample goes first.
    order: Vec<u32>,
    /// The turns: cosine and sine.
    turns: Vec<[f32; 2]>,
}

impl Fft {
    pub fn new(size: usize) -> Self {
        assert!(size.is_power_of_two() && size >= 2);
        let bits = size.trailing_zeros();
        let order = (0..size as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect();
        let turns = (0..size / 2)
            .map(|i| {
                let a = -(i as f64) / size as f64 * std::f64::consts::TAU;
                [a.cos() as f32, a.sin() as f32]
            })
            .collect();
        Self { order, turns }
    }

    pub fn forward(&self, x: &mut [[f32; 2]]) {
        self.run(x, 1.0);
    }

    /// Undoes [`Self::forward`].
    pub fn backward(&self, x: &mut [[f32; 2]]) {
        self.run(x, -1.0);
        let scale = 1.0 / x.len() as f32;
        x.iter_mut().for_each(|v| *v = [v[0] * scale, v[1] * scale]);
    }

    fn run(&self, x: &mut [[f32; 2]], direction: f32) {
        let size = self.order.len();
        assert_eq!(x.len(), size);
        for (i, &to) in self.order.iter().enumerate() {
            if i < to as usize {
                x.swap(i, to as usize);
            }
        }
        let mut half = 1;
        while half < size {
            let step = size / (half * 2);
            for group in x.chunks_exact_mut(half * 2) {
                let (low, high) = group.split_at_mut(half);
                for (k, (a, b)) in low.iter_mut().zip(high).enumerate() {
                    let [c, s] = self.turns[k * step];
                    let s = s * direction;
                    let t = [b[0] * c - b[1] * s, b[0] * s + b[1] * c];
                    *b = [a[0] - t[0], a[1] - t[1]];
                    *a = [a[0] + t[0], a[1] + t[1]];
                }
            }
            half *= 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wave_is_one_frequency_and_comes_back() {
        let size = 256;
        let fft = Fft::new(size);
        let wave: Vec<[f32; 2]> = (0..size).map(|i| [(i as f32 * 5.0 / size as f32 * std::f32::consts::TAU).cos(), 0.0]).collect();
        let mut x = wave.clone();
        fft.forward(&mut x);
        for (bin, v) in x.iter().enumerate() {
            let level = (v[0] * v[0] + v[1] * v[1]).sqrt();
            let wanted = if bin == 5 || bin == size - 5 { size as f32 / 2.0 } else { 0.0 };
            assert!((level - wanted).abs() < 1e-3, "{bin}: {level}");
        }
        fft.backward(&mut x);
        assert!(x.iter().zip(&wave).all(|(a, b)| (a[0] - b[0]).abs() < 1e-5 && a[1].abs() < 1e-5));
    }
}
