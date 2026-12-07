//! Host response for the board's login challenge.
//!
//! Ported to Rust from `Sources/OdysseyCore/ControllerAuthentication.swift` in
//! <https://github.com/Fulviuus/macdissey-3d>, commit 846e8ef. The key is a constant
//! common to these controllers, not a user's credential. It is included for
//! interoperability with hardware the user owns (17 U.S.C. §1201(f); Article 6 of
//! Directive 2009/24/EC). Licence of the original:
//!
//! MIT License
//!
//! Copyright (c) 2026 Fulviuus
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy
//! of this software and associated documentation files (the "Software"), to deal
//! in the Software without restriction, including without limitation the rights
//! to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! copies of the Software, and to permit persons to whom the Software is
//! furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all
//! copies or substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! SOFTWARE.

use hmac::{Hmac, Mac};
use sha3::Sha3_256;

const KEY: [u8; 16] = [
    0xdb, 0xa4, 0x44, 0xfb, 0x61, 0xc9, 0x06, 0xf2, 0xe7, 0x4c, 0x45, 0xa0, 0xf9, 0xb3, 0x6d, 0x8d,
];

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = Hmac::<Sha3_256>::new_from_slice(key).expect("HMAC accepts any key length");
    for p in parts {
        mac.update(p);
    }
    mac.finalize().into_bytes().into()
}

fn digest(nonce: &[u8; 64], secure_chip: &[u8; 16]) -> [u8; 32] {
    let mut prefix = [0u8; 40];
    prefix[..8].copy_from_slice(&secure_chip[6..14]);
    prefix[8..24].fill(0xff);
    let (first, second) = nonce.split_at(32);
    let derived = hmac(&KEY, &[&prefix, first, &[0x80, secure_chip[14], 0]]);
    hmac(&derived, &[&prefix, second, &[0, secure_chip[14], 0]])
}

/// Response to the board's 64-byte challenge, given `ChipID` and `SEChipID`.
pub(crate) fn host_response(
    board_nonce: &[u8; 64],
    chip: &[u8; 16],
    secure_chip: &[u8; 16],
) -> [u8; 32] {
    let mut out = digest(board_nonce, secure_chip);
    for (i, b) in out.iter_mut().enumerate() {
        *b ^= chip[i % 16];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::decode_hex;

    /// Checks against logins captured from a real unit. The vectors identify that unit, so
    /// they live in the git-ignored `local/auth-vectors.txt`; run with `-- --ignored`.
    #[test]
    #[ignore = "needs local/auth-vectors.txt"]
    fn matches_captured_logins() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../local/auth-vectors.txt");
        let text = std::fs::read_to_string(path).expect("local/auth-vectors.txt");
        let (mut chip, mut secure, mut checked) = (None, None, 0);
        for line in text.lines() {
            match line.split_whitespace().collect::<Vec<_>>()[..] {
                ["chip", v] => chip = decode_hex::<16>(v),
                ["sechip", v] => secure = decode_hex::<16>(v),
                ["vector", nonce, expected] => {
                    let nonce = decode_hex::<64>(nonce).unwrap();
                    let got = host_response(&nonce, &chip.unwrap(), &secure.unwrap());
                    assert_eq!(Some(got), decode_hex::<32>(expected));
                    checked += 1;
                }
                _ => panic!("bad line in auth-vectors.txt"),
            }
        }
        assert!(checked >= 2);
    }
}
