// QR Model 2, version 2-L, byte mode. Its 32-byte payload holds the full IPv4
// browser URL, including HTTPS, a five-digit port, and a trailing slash.
const SIZE: usize = 25;
const QUIET: usize = 4;
pub(crate) const IMAGE_SIZE: usize = SIZE + 2 * QUIET;
const DATA_BYTES: usize = 34;
const CHECK_BYTES: usize = 10;

pub(crate) struct BrowserQr([[Option<bool>; SIZE]; SIZE]);

impl BrowserQr {
    pub(crate) fn encode(url: &str) -> Option<Self> {
        if url.len() > DATA_BYTES - 2 {
            return None;
        }
        // Four mode bits, eight length bits, then eight bits per character.
        let length = url.len() as u8;
        let mut words = [0; DATA_BYTES];
        words[0] = 0x40 | (length >> 4);
        let mut pending = length << 4;
        for (i, byte) in url.bytes().enumerate() {
            words[i + 1] = pending | (byte >> 4);
            pending = byte << 4;
        }
        words[url.len() + 1] = pending;
        for (i, word) in words[url.len() + 2..].iter_mut().enumerate() {
            *word = [0xec, 0x11][i % 2];
        }

        let check = correction(&words);
        let mut bits = words
            .into_iter()
            .chain(check)
            .flat_map(|word| (0..8).rev().map(move |bit| word & (1 << bit) != 0));
        let mut code = Self([[None; SIZE]; SIZE]);
        code.draw_patterns();
        let mut right = SIZE - 1;
        let mut up = true;
        while right > 0 {
            if right == 6 {
                right -= 1;
            }
            for row in 0..SIZE {
                let y = if up { SIZE - 1 - row } else { row };
                for x in [right, right - 1] {
                    if code.0[y][x].is_none() {
                        let bit = bits.next().unwrap_or(false);
                        code.set(x, y, bit ^ ((x + y) % 2 == 0));
                    }
                }
            }
            up = !up;
            right = right.saturating_sub(2);
        }
        debug_assert!(bits.next().is_none());
        Some(code)
    }

    pub(crate) fn dark(&self, x: usize, y: usize) -> bool {
        if !(QUIET..QUIET + SIZE).contains(&x) || !(QUIET..QUIET + SIZE).contains(&y) {
            return false;
        }
        self.0[y - QUIET][x - QUIET].unwrap_or(false)
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.0[y][x] = Some(dark);
    }

    fn draw_patterns(&mut self) {
        for i in 8..SIZE - 8 {
            self.set(i, 6, i % 2 == 0);
            self.set(6, i, i % 2 == 0);
        }
        // Finder patterns and their single-module white separators.
        for (left, top) in [(0, 0), (SIZE - 8, 0), (0, SIZE - 8)] {
            for dy in 0..8 {
                for dx in 0..8 {
                    let x = if left == 0 { dx } else { 7 - dx };
                    let y = if top == 0 { dy } else { 7 - dy };
                    let rim = dx == 0 || dx == 6 || dy == 0 || dy == 6;
                    let center = (2..=4).contains(&dx) && (2..=4).contains(&dy);
                    self.set(left + x, top + y, dx < 7 && dy < 7 && (rim || center));
                }
            }
        }
        // Version 2 has one alignment pattern outside the finder corners.
        for y in 16_usize..=20 {
            for x in 16_usize..=20 {
                self.set(x, y, x.abs_diff(18).max(y.abs_diff(18)) != 1);
            }
        }
        // Standard format word for error correction L and mask 0.
        let format = |i: usize| (0x77c4_u16 >> i) & 1 != 0;
        for i in 0..=5 {
            self.set(8, i, format(i));
        }
        self.set(8, 7, format(6));
        self.set(8, 8, format(7));
        self.set(7, 8, format(8));
        for i in 9..15 {
            self.set(14 - i, 8, format(i));
        }
        for i in 0..8 {
            self.set(SIZE - 1 - i, 8, format(i));
        }
        for i in 8..15 {
            self.set(8, SIZE - 15 + i, format(i));
        }
        self.set(8, SIZE - 8, true);
    }
}

fn correction(data: &[u8; DATA_BYTES]) -> [u8; CHECK_BYTES] {
    // QR version 2-L uses a single Reed–Solomon block. Build the generator
    // from the first ten powers of 2 in the QR field GF(256).
    let mut polynomial = [0; CHECK_BYTES + 1];
    polynomial[0] = 1;
    let mut root = 1;
    for degree in 0..CHECK_BYTES {
        for j in (0..=degree).rev() {
            polynomial[j + 1] ^= multiply(polynomial[j], root);
        }
        root = multiply(root, 2);
    }
    let mut remainder = [0; CHECK_BYTES];
    for &byte in data {
        let factor = byte ^ remainder[0];
        remainder.rotate_left(1);
        remainder[CHECK_BYTES - 1] = 0;
        for (word, &coef) in remainder.iter_mut().zip(&polynomial[1..]) {
            *word ^= multiply(coef, factor);
        }
    }
    remainder
}

fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        let overflow = a & 0x80 != 0;
        a <<= 1;
        if overflow {
            a ^= 0x1d;
        }
        b >>= 1;
    }
    product
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_reference_symbol_and_keeps_a_white_quiet_zone() {
        let expected_rows = [
            0x1fc437f, 0x1048e41, 0x175235d, 0x174935d, 0x1749b5d, 0x1047241, 0x1fd557f, 0x0012900,
            0x1df1fc4, 0x158b461, 0x0bd7537, 0x0bbdc22, 0x1e56c6b, 0x049ec69, 0x16e8d67, 0x0c3a9d2,
            0x11e5ff8, 0x001ff1b, 0x1fd335b, 0x1059f1a, 0x1753df8, 0x174eebc, 0x1754911, 0x1051d5a,
            0x1fdbd23,
        ];
        let url = "https://192.0.2.25:9257/";
        let code = BrowserQr::encode(url).unwrap();
        for (y, expected) in expected_rows.into_iter().enumerate() {
            let row = (0..SIZE).fold(0u32, |row, x| {
                (row << 1) | u32::from(code.dark(x + QUIET, y + QUIET))
            });
            assert_eq!(row, expected);
        }
        for y in 0..IMAGE_SIZE {
            for x in 0..IMAGE_SIZE {
                if !(QUIET..QUIET + SIZE).contains(&x) || !(QUIET..QUIET + SIZE).contains(&y) {
                    assert!(!code.dark(x, y));
                }
            }
        }
        let changed_port = BrowserQr::encode("https://192.0.2.25:9258/").unwrap();
        assert_ne!(code.0, changed_port.0);
        assert!(BrowserQr::encode("https://255.255.255.255:65535/").is_some());
    }
}
