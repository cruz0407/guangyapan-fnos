// Streaming SHA-1 (RFC 3174) used for legacy GCID/CID digests.
//
// Throughput notes (D24): the compression function keeps the 80-word message
// schedule in a fixed array with the expansion and all 80 rounds fully unrolled
// at constant indices, and `update` compresses full 64-byte blocks straight out
// of the caller's slice. This removes the per-round `match`, the per-block
// `copy_from_slice` into a temporary [u8; 64] and the bounds-checked schedule
// rebuild, without changing any digest.

#[derive(Clone)]
pub struct Sha1 {
    state: [u32; 5],
    buffer: [u8; 64],
    buffer_len: usize,
    total_len: u64,
}

impl Default for Sha1 {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha1 {
    pub fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0],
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

    pub fn finalize(mut self) -> [u8; 20] {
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
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        compress(&mut self.state, &block);
        let mut out = [0u8; 20];
        for (chunk, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(self.state) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    #[inline]
    pub fn digest(data: &[u8]) -> [u8; 20] {
        let mut hasher = Self::new();
        hasher.update(data);
        hasher.finalize()
    }
}

#[inline(always)]
fn compress(state: &mut [u32; 5], block: &[u8; 64]) {
    let mut w = [0u32; 80];
    let words = block.as_chunks::<4>().0;
    w[0] = u32::from_be_bytes(words[0]);
    w[1] = u32::from_be_bytes(words[1]);
    w[2] = u32::from_be_bytes(words[2]);
    w[3] = u32::from_be_bytes(words[3]);
    w[4] = u32::from_be_bytes(words[4]);
    w[5] = u32::from_be_bytes(words[5]);
    w[6] = u32::from_be_bytes(words[6]);
    w[7] = u32::from_be_bytes(words[7]);
    w[8] = u32::from_be_bytes(words[8]);
    w[9] = u32::from_be_bytes(words[9]);
    w[10] = u32::from_be_bytes(words[10]);
    w[11] = u32::from_be_bytes(words[11]);
    w[12] = u32::from_be_bytes(words[12]);
    w[13] = u32::from_be_bytes(words[13]);
    w[14] = u32::from_be_bytes(words[14]);
    w[15] = u32::from_be_bytes(words[15]);
    w[16] = (w[13] ^ w[8] ^ w[2] ^ w[0]).rotate_left(1);
    w[17] = (w[14] ^ w[9] ^ w[3] ^ w[1]).rotate_left(1);
    w[18] = (w[15] ^ w[10] ^ w[4] ^ w[2]).rotate_left(1);
    w[19] = (w[16] ^ w[11] ^ w[5] ^ w[3]).rotate_left(1);
    w[20] = (w[17] ^ w[12] ^ w[6] ^ w[4]).rotate_left(1);
    w[21] = (w[18] ^ w[13] ^ w[7] ^ w[5]).rotate_left(1);
    w[22] = (w[19] ^ w[14] ^ w[8] ^ w[6]).rotate_left(1);
    w[23] = (w[20] ^ w[15] ^ w[9] ^ w[7]).rotate_left(1);
    w[24] = (w[21] ^ w[16] ^ w[10] ^ w[8]).rotate_left(1);
    w[25] = (w[22] ^ w[17] ^ w[11] ^ w[9]).rotate_left(1);
    w[26] = (w[23] ^ w[18] ^ w[12] ^ w[10]).rotate_left(1);
    w[27] = (w[24] ^ w[19] ^ w[13] ^ w[11]).rotate_left(1);
    w[28] = (w[25] ^ w[20] ^ w[14] ^ w[12]).rotate_left(1);
    w[29] = (w[26] ^ w[21] ^ w[15] ^ w[13]).rotate_left(1);
    w[30] = (w[27] ^ w[22] ^ w[16] ^ w[14]).rotate_left(1);
    w[31] = (w[28] ^ w[23] ^ w[17] ^ w[15]).rotate_left(1);
    w[32] = (w[29] ^ w[24] ^ w[18] ^ w[16]).rotate_left(1);
    w[33] = (w[30] ^ w[25] ^ w[19] ^ w[17]).rotate_left(1);
    w[34] = (w[31] ^ w[26] ^ w[20] ^ w[18]).rotate_left(1);
    w[35] = (w[32] ^ w[27] ^ w[21] ^ w[19]).rotate_left(1);
    w[36] = (w[33] ^ w[28] ^ w[22] ^ w[20]).rotate_left(1);
    w[37] = (w[34] ^ w[29] ^ w[23] ^ w[21]).rotate_left(1);
    w[38] = (w[35] ^ w[30] ^ w[24] ^ w[22]).rotate_left(1);
    w[39] = (w[36] ^ w[31] ^ w[25] ^ w[23]).rotate_left(1);
    w[40] = (w[37] ^ w[32] ^ w[26] ^ w[24]).rotate_left(1);
    w[41] = (w[38] ^ w[33] ^ w[27] ^ w[25]).rotate_left(1);
    w[42] = (w[39] ^ w[34] ^ w[28] ^ w[26]).rotate_left(1);
    w[43] = (w[40] ^ w[35] ^ w[29] ^ w[27]).rotate_left(1);
    w[44] = (w[41] ^ w[36] ^ w[30] ^ w[28]).rotate_left(1);
    w[45] = (w[42] ^ w[37] ^ w[31] ^ w[29]).rotate_left(1);
    w[46] = (w[43] ^ w[38] ^ w[32] ^ w[30]).rotate_left(1);
    w[47] = (w[44] ^ w[39] ^ w[33] ^ w[31]).rotate_left(1);
    w[48] = (w[45] ^ w[40] ^ w[34] ^ w[32]).rotate_left(1);
    w[49] = (w[46] ^ w[41] ^ w[35] ^ w[33]).rotate_left(1);
    w[50] = (w[47] ^ w[42] ^ w[36] ^ w[34]).rotate_left(1);
    w[51] = (w[48] ^ w[43] ^ w[37] ^ w[35]).rotate_left(1);
    w[52] = (w[49] ^ w[44] ^ w[38] ^ w[36]).rotate_left(1);
    w[53] = (w[50] ^ w[45] ^ w[39] ^ w[37]).rotate_left(1);
    w[54] = (w[51] ^ w[46] ^ w[40] ^ w[38]).rotate_left(1);
    w[55] = (w[52] ^ w[47] ^ w[41] ^ w[39]).rotate_left(1);
    w[56] = (w[53] ^ w[48] ^ w[42] ^ w[40]).rotate_left(1);
    w[57] = (w[54] ^ w[49] ^ w[43] ^ w[41]).rotate_left(1);
    w[58] = (w[55] ^ w[50] ^ w[44] ^ w[42]).rotate_left(1);
    w[59] = (w[56] ^ w[51] ^ w[45] ^ w[43]).rotate_left(1);
    w[60] = (w[57] ^ w[52] ^ w[46] ^ w[44]).rotate_left(1);
    w[61] = (w[58] ^ w[53] ^ w[47] ^ w[45]).rotate_left(1);
    w[62] = (w[59] ^ w[54] ^ w[48] ^ w[46]).rotate_left(1);
    w[63] = (w[60] ^ w[55] ^ w[49] ^ w[47]).rotate_left(1);
    w[64] = (w[61] ^ w[56] ^ w[50] ^ w[48]).rotate_left(1);
    w[65] = (w[62] ^ w[57] ^ w[51] ^ w[49]).rotate_left(1);
    w[66] = (w[63] ^ w[58] ^ w[52] ^ w[50]).rotate_left(1);
    w[67] = (w[64] ^ w[59] ^ w[53] ^ w[51]).rotate_left(1);
    w[68] = (w[65] ^ w[60] ^ w[54] ^ w[52]).rotate_left(1);
    w[69] = (w[66] ^ w[61] ^ w[55] ^ w[53]).rotate_left(1);
    w[70] = (w[67] ^ w[62] ^ w[56] ^ w[54]).rotate_left(1);
    w[71] = (w[68] ^ w[63] ^ w[57] ^ w[55]).rotate_left(1);
    w[72] = (w[69] ^ w[64] ^ w[58] ^ w[56]).rotate_left(1);
    w[73] = (w[70] ^ w[65] ^ w[59] ^ w[57]).rotate_left(1);
    w[74] = (w[71] ^ w[66] ^ w[60] ^ w[58]).rotate_left(1);
    w[75] = (w[72] ^ w[67] ^ w[61] ^ w[59]).rotate_left(1);
    w[76] = (w[73] ^ w[68] ^ w[62] ^ w[60]).rotate_left(1);
    w[77] = (w[74] ^ w[69] ^ w[63] ^ w[61]).rotate_left(1);
    w[78] = (w[75] ^ w[70] ^ w[64] ^ w[62]).rotate_left(1);
    w[79] = (w[76] ^ w[71] ^ w[65] ^ w[63]).rotate_left(1);
    let [mut a, mut b, mut c, mut d, mut e] = *state;

    // One compression round; `w[$i]` uses a literal index so the schedule load
    // is a register operand and no bounds check or `match` remains.
    macro_rules! round {
        ($f:expr, $k:expr, $i:expr) => {
            let temp = a
                .rotate_left(5)
                .wrapping_add($f)
                .wrapping_add(e)
                .wrapping_add($k)
                .wrapping_add(w[$i]);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        };
    }

    // Rounds 0..20: Ch(x, y, z) = z ^ (x & (y ^ z))
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 0);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 1);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 2);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 3);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 4);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 5);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 6);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 7);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 8);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 9);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 10);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 11);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 12);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 13);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 14);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 15);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 16);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 17);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 18);
    round!(d ^ (b & (c ^ d)), 0x5a827999u32, 19);

    // Rounds 20..40: Parity(x, y, z) = x ^ y ^ z
    round!(b ^ c ^ d, 0x6ed9eba1u32, 20);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 21);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 22);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 23);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 24);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 25);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 26);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 27);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 28);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 29);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 30);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 31);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 32);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 33);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 34);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 35);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 36);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 37);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 38);
    round!(b ^ c ^ d, 0x6ed9eba1u32, 39);

    // Rounds 40..60: Maj(x, y, z) = (x & y) | (x & z) | (y & z)
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 40);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 41);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 42);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 43);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 44);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 45);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 46);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 47);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 48);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 49);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 50);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 51);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 52);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 53);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 54);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 55);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 56);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 57);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 58);
    round!((b & c) | (b & d) | (c & d), 0x8f1bbcdcu32, 59);

    // Rounds 60..80: Parity(x, y, z) = x ^ y ^ z
    round!(b ^ c ^ d, 0xca62c1d6u32, 60);
    round!(b ^ c ^ d, 0xca62c1d6u32, 61);
    round!(b ^ c ^ d, 0xca62c1d6u32, 62);
    round!(b ^ c ^ d, 0xca62c1d6u32, 63);
    round!(b ^ c ^ d, 0xca62c1d6u32, 64);
    round!(b ^ c ^ d, 0xca62c1d6u32, 65);
    round!(b ^ c ^ d, 0xca62c1d6u32, 66);
    round!(b ^ c ^ d, 0xca62c1d6u32, 67);
    round!(b ^ c ^ d, 0xca62c1d6u32, 68);
    round!(b ^ c ^ d, 0xca62c1d6u32, 69);
    round!(b ^ c ^ d, 0xca62c1d6u32, 70);
    round!(b ^ c ^ d, 0xca62c1d6u32, 71);
    round!(b ^ c ^ d, 0xca62c1d6u32, 72);
    round!(b ^ c ^ d, 0xca62c1d6u32, 73);
    round!(b ^ c ^ d, 0xca62c1d6u32, 74);
    round!(b ^ c ^ d, 0xca62c1d6u32, 75);
    round!(b ^ c ^ d, 0xca62c1d6u32, 76);
    round!(b ^ c ^ d, 0xca62c1d6u32, 77);
    round!(b ^ c ^ d, 0xca62c1d6u32, 78);
    round!(b ^ c ^ d, 0xca62c1d6u32, 79);

    state[0] = state[0].wrapping_add(a);
    state[1] = state[1].wrapping_add(b);
    state[2] = state[2].wrapping_add(c);
    state[3] = state[3].wrapping_add(d);
    state[4] = state[4].wrapping_add(e);
}
