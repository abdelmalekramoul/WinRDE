//! Pure-Rust ISO/IEC 18004 QR Code encoder (Byte mode, EC Level L, versions 1..=10).
//! Zero Windows calls and zero external crate dependencies; easily unit-tested in isolation.

// RS block specs for EC Level L, versions 1..=10: (count1, total1, data1, count2, total2, data2)
const RS_L: [(usize, usize, usize, usize, usize, usize); 10] = [
    (1, 26, 19, 0, 0, 0),    // V1 (21x21)
    (1, 44, 34, 0, 0, 0),    // V2 (25x25)
    (1, 70, 55, 0, 0, 0),    // V3 (29x29)
    (1, 100, 80, 0, 0, 0),   // V4 (33x33)
    (1, 134, 108, 0, 0, 0),  // V5 (37x37)
    (2, 86, 68, 0, 0, 0),    // V6 (41x41)
    (2, 98, 78, 0, 0, 0),    // V7 (45x45)
    (2, 121, 97, 0, 0, 0),   // V8 (49x49)
    (2, 146, 116, 0, 0, 0),  // V9 (53x53)
    (2, 86, 68, 2, 87, 69),  // V10 (57x57)
];

const ALIGN: [&[usize]; 10] = [
    &[], &[6, 18], &[6, 22], &[6, 26], &[6, 30], &[6, 34],
    &[6, 22, 38], &[6, 24, 42], &[6, 26, 46], &[6, 28, 50],
];

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 { r ^= a; }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi { a ^= 0x1D; }
        b >>= 1;
    }
    r
}

fn rs_remainder(data: &[u8], ec_len: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut alpha = 1u8;
    for _ in 0..ec_len {
        let mut next = vec![0u8; poly.len() + 1];
        for (j, &c) in poly.iter().enumerate() {
            next[j] ^= c;
            next[j + 1] ^= gf_mul(c, alpha);
        }
        poly = next;
        alpha = gf_mul(alpha, 2);
    }
    let mut rem = vec![0u8; ec_len];
    for &b in data {
        let factor = b ^ rem[0];
        rem.copy_within(1.., 0);
        rem[ec_len - 1] = 0;
        for j in 0..ec_len { rem[j] ^= gf_mul(poly[j + 1], factor); }
    }
    rem
}

fn format_bits(mask: u32) -> u32 {
    let data = (0b01 << 3) | (mask & 7); // EC Level L = 01
    let mut d = data << 10;
    for i in (0..5).rev() { if ((d >> (i + 10)) & 1) != 0 { d ^= 0x537 << i; } }
    ((data << 10) | d) ^ 0x5412
}

fn version_bits(ver: usize) -> u32 {
    let mut d = (ver as u32) << 12;
    for i in (0..6).rev() { if ((d >> (i + 12)) & 1) != 0 { d ^= 0x1F25 << i; } }
    ((ver as u32) << 12) | d
}

fn mask_bit(mask: u8, r: usize, c: usize) -> bool {
    match mask {
        0 => (r + c).is_multiple_of(2),
        1 => r.is_multiple_of(2),
        2 => c.is_multiple_of(3),
        3 => (r + c).is_multiple_of(3),
        4 => ((r / 2) + (c / 3)).is_multiple_of(2),
        5 => ((r * c) % 2) + ((r * c) % 3) == 0,
        6 => (((r * c) % 2) + ((r * c) % 3)).is_multiple_of(2),
        _ => (((r + c) % 2) + ((r * c) % 3)).is_multiple_of(2),
    }
}

fn penalty(size: usize, m: &[u8]) -> u32 {
    let mut score = 0u32;
    let at = |r: usize, c: usize| m[r * size + c];
    for r in 0..size {
        let (mut rc, mut rr) = (1u32, 1u32);
        for c in 1..size {
            if at(r, c) == at(r, c - 1) { rr += 1; if rr == 5 { score += 3; } else if rr > 5 { score += 1; } } else { rr = 1; }
            if at(c, r) == at(c - 1, r) { rc += 1; if rc == 5 { score += 3; } else if rc > 5 { score += 1; } } else { rc = 1; }
        }
    }
    for r in 0..size - 1 {
        for c in 0..size - 1 {
            let v = at(r, c);
            if v == at(r, c + 1) && v == at(r + 1, c) && v == at(r + 1, c + 1) { score += 3; }
        }
    }
    let dark = m.iter().filter(|&&v| v != 0).count() as i32;
    let pct = (dark * 100) / (size * size) as i32;
    score + ((pct - 50).abs() / 5) as u32 * 10
}

/// Encodes `text` as a QR matrix `(side, modules)` where `modules[r * side + c] == 1` is dark.
pub fn encode(text: &str) -> Option<(usize, Vec<u8>)> {
    let bytes = text.as_bytes();
    let ver = (1..=10usize).find(|&v| {
        let (c1, _, d1, c2, _, d2) = RS_L[v - 1];
        4 + (if v <= 9 { 8 } else { 16 }) + bytes.len() * 8 <= (c1 * d1 + c2 * d2) * 8
    })?;
    let (c1, t1, d1, c2, t2, d2) = RS_L[ver - 1];
    let total_data = c1 * d1 + c2 * d2;

    let mut bits = Vec::with_capacity(total_data * 8);
    let push = |bits: &mut Vec<bool>, val: u32, n: usize| {
        for i in (0..n).rev() { bits.push(((val >> i) & 1) != 0); }
    };
    push(&mut bits, 0b0100, 4);
    push(&mut bits, bytes.len() as u32, if ver <= 9 { 8 } else { 16 });
    for &b in bytes { push(&mut bits, b as u32, 8); }
    let term = (total_data * 8 - bits.len()).min(4);
    push(&mut bits, 0, term);
    while !bits.len().is_multiple_of(8) { bits.push(false); }
    let mut cw: Vec<u8> = bits.chunks(8).map(|ch| ch.iter().fold(0u8, |a, &b| (a << 1) | u8::from(b))).collect();
    for i in 0..total_data - cw.len() { cw.push(if i.is_multiple_of(2) { 0xEC } else { 0x11 }); }

    let (mut d_blks, mut e_blks, mut off) = (Vec::new(), Vec::new(), 0usize);
    for (cnt, tot, dat) in [(c1, t1, d1), (c2, t2, d2)] {
        for _ in 0..cnt {
            let sl = cw[off..off + dat].to_vec();
            off += dat;
            e_blks.push(rs_remainder(&sl, tot - dat));
            d_blks.push(sl);
        }
    }
    let max_d = d_blks.iter().map(Vec::len).max().unwrap_or(0);
    let max_e = e_blks.iter().map(Vec::len).max().unwrap_or(0);
    let mut stream = Vec::with_capacity(c1 * t1 + c2 * t2);
    for i in 0..max_d { for b in &d_blks { if let Some(&v) = b.get(i) { stream.push(v); } } }
    for i in 0..max_e { for b in &e_blks { if let Some(&v) = b.get(i) { stream.push(v); } } }

    let size = ver * 4 + 17;
    let (mut base, mut func) = (vec![0u8; size * size], vec![false; size * size]);
    let set = |r: usize, c: usize, dark: bool, base: &mut [u8], func: &mut [bool]| {
        base[r * size + c] = u8::from(dark);
        func[r * size + c] = true;
    };

    for (fr, fc) in [(0usize, 0usize), (0, size - 7), (size - 7, 0)] {
        for dr in -1i32..=7 {
            for dc in -1i32..=7 {
                let (rr, cc) = (fr as i32 + dr, fc as i32 + dc);
                if rr >= 0 && cc >= 0 && (rr as usize) < size && (cc as usize) < size {
                    let dark = (0..=6).contains(&dr) && (0..=6).contains(&dc)
                        && (dr == 0 || dr == 6 || dc == 0 || dc == 6 || ((2..=4).contains(&dr) && (2..=4).contains(&dc)));
                    set(rr as usize, cc as usize, dark, &mut base, &mut func);
                }
            }
        }
    }
    for i in 8..size - 8 {
        if !func[6 * size + i] { set(6, i, i.is_multiple_of(2), &mut base, &mut func); }
        if !func[i * size + 6] { set(i, 6, i.is_multiple_of(2), &mut base, &mut func); }
    }
    for &ar in ALIGN[ver - 1] {
        for &ac in ALIGN[ver - 1] {
            if func[ar * size + ac] { continue; }
            for dr in -2i32..=2 {
                for dc in -2i32..=2 {
                    set((ar as i32 + dr) as usize, (ac as i32 + dc) as usize, dr.abs().max(dc.abs()) != 1, &mut base, &mut func);
                }
            }
        }
    }
    set(size - 8, 8, true, &mut base, &mut func);
    for i in 0..9 { if i != 6 { func[8 * size + i] = true; func[i * size + 8] = true; } }
    for i in 0..8 { func[8 * size + (size - 1 - i)] = true; func[(size - 1 - i) * size + 8] = true; }
    if ver >= 7 {
        let vi = version_bits(ver);
        for i in 0..18 {
            let dark = ((vi >> i) & 1) != 0;
            let (a, b) = (i / 3, size - 11 + (i % 3));
            set(a, b, dark, &mut base, &mut func);
            set(b, a, dark, &mut base, &mut func);
        }
    }

    let (mut bi, total_bits, mut col, mut up) = (0usize, stream.len() * 8, (size - 1) as i32, true);
    while col > 0 {
        if col == 6 { col -= 1; }
        for step in 0..size {
            let r = if up { size - 1 - step } else { step };
            for dx in 0..2 {
                let c = (col - dx) as usize;
                if !func[r * size + c] {
                    let dark = bi < total_bits && ((stream[bi / 8] >> (7 - (bi % 8))) & 1) != 0;
                    base[r * size + c] = u8::from(dark);
                    bi += 1;
                }
            }
        }
        up = !up;
        col -= 2;
    }

    let (mut best_sc, mut best) = (u32::MAX, Vec::new());
    for mask in 0..8u8 {
        let mut cand = base.clone();
        for r in 0..size {
            for c in 0..size {
                if !func[r * size + c] && mask_bit(mask, r, c) { cand[r * size + c] ^= 1; }
            }
        }
        let fmt = format_bits(mask as u32);
        for i in 0..15 {
            let bit = u8::from(((fmt >> i) & 1) != 0);
            if i < 6 { cand[i * size + 8] = bit; }
            else if i < 8 { cand[(i + 1) * size + 8] = bit; }
            else { cand[(size - 15 + i) * size + 8] = bit; }
            if i < 8 { cand[8 * size + (size - 1 - i)] = bit; }
            else if i < 9 { cand[8 * size + (15 - i)] = bit; }
            else { cand[8 * size + (14 - i)] = bit; }
        }
        let sc = penalty(size, &cand);
        if sc < best_sc { best_sc = sc; best = cand; }
    }
    Some((size, best))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_versions_1_3_7_with_valid_finders_and_format_info() {
        assert_eq!(format_bits(0), 0x77C4); // ISO/IEC 18004 Table C.1 (Level L, Mask 0)
        assert_eq!(version_bits(7), 0x07C94); // ISO/IEC 18004 Table D.1 (Version 7)
        for (input, want_sz) in [
            ("hi", 21),
            ("http://192.168.43.12:51234/s/AbCd123456", 29),
            (&"a".repeat(140), 45),
        ] {
            let (sz, bits) = encode(input).expect("qr");
            assert_eq!(sz, want_sz);
            assert_eq!(bits.len(), sz * sz);
            for (fr, fc) in [(0, 0), (0, sz - 7), (sz - 7, 0)] {
                assert_eq!(bits[fr * sz + fc], 1);
                assert_eq!(bits[(fr + 3) * sz + (fc + 3)], 1);
                assert_eq!(bits[(fr + 1) * sz + (fc + 1)], 0);
            }
            assert_eq!(bits[(sz - 8) * sz + 8], 1);
        }
    }
}
