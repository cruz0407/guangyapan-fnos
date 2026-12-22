// Streaming MD5 (RFC 1321) used for the legacy upload hash contract.
//
// Throughput notes (D24): the compression function loads the 16 message words
// into registers once and runs the 64 steps unrolled with constant indices, so
// there is no per-step match dispatch, no message schedule array and no per-
// block `copy_from_slice` into a temporary [u8; 64]. `update` compresses full
// blocks straight out of the caller's slice and only copies the trailing
// partial block into the fixed 64-byte buffer. The digest values are unchanged.

const K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
    0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
    0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
    0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
    0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
    0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
    0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
    0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];

#[derive(Clone)]
pub struct Md5 {
    state: [u32; 4],
    buffer: [u8; 64],
    buffer_len: usize,
    total_len: u64,
}

impl Default for Md5 {
    fn default() -> Self {
        Self::new()
    }
}

impl Md5 {
    pub fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            buffer: [0; 64],
            buffer_len: 0,
            total_len: 0,
        }
    }

    pub fn update(&mut self, mut data: &[u8]) {
        self.total_len = self.total_len.wrapping_add(data.len() as u64);
        if self.buffer_len > 0 {
            let take = (64 - self.buffer_len).min(data.len());
            self.buffer[self.buffer_len..self.buffer_len + take].copy_from_slice(&data[..take]);
            self.buffer_len += take;
            data = &data[take..];
            if self.buffer_len == 64 {
                let block = self.buffer;
                compress(&mut self.state, &block);
                self.buffer_len = 0;
            }
        }
        // Full blocks are compressed straight from the caller's slice; only the
        // trailing partial block is copied into the fixed 64-byte buffer.
        let (blocks, rest) = data.as_chunks::<64>();
        for block in blocks {
            compress(&mut self.state, block);
        }
        if !rest.is_empty() {
            self.buffer[..rest.len()].copy_from_slice(rest);
            self.buffer_len = rest.len();
        }
    }

    pub fn finalize(mut self) -> [u8; 16] {
        let bit_len = self.total_len.wrapping_mul(8);
        self.buffer[self.buffer_len] = 0x80;
        self.buffer_len += 1;
        if self.buffer_len > 56 {
            for byte in &mut self.buffer[self.buffer_len..64] {
                *byte = 0;
            }
            let block = self.buffer;
            compress(&mut self.state, &block);
            self.buffer = [0; 64];
            self.buffer_len = 0;
        }
        for byte in &mut self.buffer[self.buffer_len..56] {
            *byte = 0;
        }
        self.buffer[56..64].copy_from_slice(&bit_len.to_le_bytes());
        let block = self.buffer;
        compress(&mut self.state, &block);
        let mut out = [0u8; 16];
        for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            chunk.copy_from_slice(&word.to_le_bytes());
        }
        out
    }

    #[inline]
    pub fn digest(data: &[u8]) -> [u8; 16] {
        let mut hasher = Self::new();
        hasher.update(data);
        hasher.finalize()
    }
}

// The four MD5 step functions, all reading their message word from a register.
// `$a + $f + ($m + $k)` is grouped so the message/constant sum is independent of
// the previous state, shortening the critical path; rotate and final add match
// RFC 1321 exactly.
macro_rules! ff {
    ($a:ident, $b:ident, $c:ident, $d:ident, $m:ident, $s:expr, $k:expr) => {
        $a = $b.wrapping_add(
            $a.wrapping_add($d ^ ($b & ($c ^ $d)))
                .wrapping_add($m.wrapping_add($k))
                .rotate_left($s),
        );
    };
}
macro_rules! gg {
    ($a:ident, $b:ident, $c:ident, $d:ident, $m:ident, $s:expr, $k:expr) => {
        $a = $b.wrapping_add(
            // G(x, y, z) = (x & z) | (y & !z). The two masked terms have
            // disjoint set bits, so adding them is exactly the OR above while
            // letting both halves issue in parallel (bit-identical results).
            $a.wrapping_add(($c & !$d).wrapping_add($d & $b))
                .wrapping_add($m.wrapping_add($k))
                .rotate_left($s),
        );
    };
}
macro_rules! hh {
    ($a:ident, $b:ident, $c:ident, $d:ident, $m:ident, $s:expr, $k:expr) => {
        $a = $b.wrapping_add(
            $a.wrapping_add($b ^ $c ^ $d)
                .wrapping_add($m.wrapping_add($k))
                .rotate_left($s),
        );
    };
}
macro_rules! ii {
    ($a:ident, $b:ident, $c:ident, $d:ident, $m:ident, $s:expr, $k:expr) => {
        $a = $b.wrapping_add(
            $a.wrapping_add($c ^ ($b | !$d))
                .wrapping_add($m.wrapping_add($k))
                .rotate_left($s),
        );
    };
}

#[inline(always)]
fn compress(state: &mut [u32; 4], block: &[u8; 64]) {
    let words = block.as_chunks::<4>().0;
    let m0 = u32::from_le_bytes(words[0]);
    let m1 = u32::from_le_bytes(words[1]);
    let m2 = u32::from_le_bytes(words[2]);
    let m3 = u32::from_le_bytes(words[3]);
    let m4 = u32::from_le_bytes(words[4]);
    let m5 = u32::from_le_bytes(words[5]);
    let m6 = u32::from_le_bytes(words[6]);
    let m7 = u32::from_le_bytes(words[7]);
    let m8 = u32::from_le_bytes(words[8]);
    let m9 = u32::from_le_bytes(words[9]);
    let m10 = u32::from_le_bytes(words[10]);
    let m11 = u32::from_le_bytes(words[11]);
    let m12 = u32::from_le_bytes(words[12]);
    let m13 = u32::from_le_bytes(words[13]);
    let m14 = u32::from_le_bytes(words[14]);
    let m15 = u32::from_le_bytes(words[15]);
    let [mut a, mut b, mut c, mut d] = *state;

    // Round 1: F(x, y, z) = z ^ (x & (y ^ z))
    ff!(a, b, c, d, m0, 7, K[0]);
    ff!(d, a, b, c, m1, 12, K[1]);
    ff!(c, d, a, b, m2, 17, K[2]);
    ff!(b, c, d, a, m3, 22, K[3]);
    ff!(a, b, c, d, m4, 7, K[4]);
    ff!(d, a, b, c, m5, 12, K[5]);
    ff!(c, d, a, b, m6, 17, K[6]);
    ff!(b, c, d, a, m7, 22, K[7]);
    ff!(a, b, c, d, m8, 7, K[8]);
    ff!(d, a, b, c, m9, 12, K[9]);
    ff!(c, d, a, b, m10, 17, K[10]);
    ff!(b, c, d, a, m11, 22, K[11]);
    ff!(a, b, c, d, m12, 7, K[12]);
    ff!(d, a, b, c, m13, 12, K[13]);
    ff!(c, d, a, b, m14, 17, K[14]);
    ff!(b, c, d, a, m15, 22, K[15]);

    // Round 2: G(x, y, z) = (x & z) | (y & !z)
    gg!(a, b, c, d, m1, 5, K[16]);
    gg!(d, a, b, c, m6, 9, K[17]);
    gg!(c, d, a, b, m11, 14, K[18]);
    gg!(b, c, d, a, m0, 20, K[19]);
    gg!(a, b, c, d, m5, 5, K[20]);
    gg!(d, a, b, c, m10, 9, K[21]);
    gg!(c, d, a, b, m15, 14, K[22]);
    gg!(b, c, d, a, m4, 20, K[23]);
    gg!(a, b, c, d, m9, 5, K[24]);
    gg!(d, a, b, c, m14, 9, K[25]);
    gg!(c, d, a, b, m3, 14, K[26]);
    gg!(b, c, d, a, m8, 20, K[27]);
    gg!(a, b, c, d, m13, 5, K[28]);
    gg!(d, a, b, c, m2, 9, K[29]);
    gg!(c, d, a, b, m7, 14, K[30]);
    gg!(b, c, d, a, m12, 20, K[31]);

    // Round 3: H(x, y, z) = x ^ y ^ z
    hh!(a, b, c, d, m5, 4, K[32]);
    hh!(d, a, b, c, m8, 11, K[33]);
    hh!(c, d, a, b, m11, 16, K[34]);
    hh!(b, c, d, a, m14, 23, K[35]);
    hh!(a, b, c, d, m1, 4, K[36]);
    hh!(d, a, b, c, m4, 11, K[37]);
    hh!(c, d, a, b, m7, 16, K[38]);
    hh!(b, c, d, a, m10, 23, K[39]);
    hh!(a, b, c, d, m13, 4, K[40]);
    hh!(d, a, b, c, m0, 11, K[41]);
    hh!(c, d, a, b, m3, 16, K[42]);
    hh!(b, c, d, a, m6, 23, K[43]);
    hh!(a, b, c, d, m9, 4, K[44]);
    hh!(d, a, b, c, m12, 11, K[45]);
    hh!(c, d, a, b, m15, 16, K[46]);
    hh!(b, c, d, a, m2, 23, K[47]);

    // Round 4: I(x, y, z) = y ^ (x | !z)
    ii!(a, b, c, d, m0, 6, K[48]);
    ii!(d, a, b, c, m7, 10, K[49]);
    ii!(c, d, a, b, m14, 15, K[50]);
    ii!(b, c, d, a, m5, 21, K[51]);
    ii!(a, b, c, d, m12, 6, K[52]);
    ii!(d, a, b, c, m3, 10, K[53]);
    ii!(c, d, a, b, m10, 15, K[54]);
    ii!(b, c, d, a, m1, 21, K[55]);
    ii!(a, b, c, d, m8, 6, K[56]);
    ii!(d, a, b, c, m15, 10, K[57]);
    ii!(c, d, a, b, m6, 15, K[58]);
    ii!(b, c, d, a, m13, 21, K[59]);
    ii!(a, b, c, d, m4, 6, K[60]);
    ii!(d, a, b, c, m11, 10, K[61]);
    ii!(c, d, a, b, m2, 15, K[62]);
    ii!(b, c, d, a, m9, 21, K[63]);

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
}
