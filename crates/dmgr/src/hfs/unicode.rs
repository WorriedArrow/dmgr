//! HFS+ file name handling.
//!
//! HFS+ stores names as UTF-16 in (Apple's variant of) Unicode canonical
//! decomposition, and the POSIX layer swaps `:` and `/`. Case-insensitive
//! volumes order catalog keys with `FastUnicodeCompare`, case-sensitive
//! (HFSX) volumes with a plain binary comparison of UTF-16 code units.

use std::cmp::Ordering;

use unicode_normalization::UnicodeNormalization;

use crate::error::{Result, invalid};

/// Maximum length of an HFS+ name in UTF-16 code units.
pub const MAX_NAME_LEN: usize = 255;

/// Ranges Apple's decomposition leaves untouched (TN1150, "Unicode Subtleties").
fn decomposition_excluded(c: char) -> bool {
    matches!(c as u32, 0x2000..=0x2FFF | 0xF900..=0xFAFF | 0x2F800..=0x2FAFF)
}

/// Decomposes a name the way HFS+ stores it, without the `:`/`/` swap.
pub fn decompose(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut run = String::new();
    for c in name.chars() {
        if decomposition_excluded(c) {
            out.extend(run.nfd());
            run.clear();
            out.push(c);
        } else {
            run.push(c);
        }
    }
    out.extend(run.nfd());
    out
}

/// Converts a POSIX file name into the UTF-16 form stored in the catalog.
pub fn to_hfs_name(name: &str) -> Result<Vec<u16>> {
    if name.is_empty() {
        return Err(invalid("empty file name"));
    }
    if name.contains('\0') {
        return Err(invalid(format!("file name {name:?} contains NUL")));
    }
    let units: Vec<u16> = decompose(name)
        .encode_utf16()
        .map(|u| match u {
            0x3A => 0x2F, // ':' -> '/'
            0x2F => 0x3A, // '/' -> ':' (only reachable for volume names)
            u => u,
        })
        .collect();
    if units.len() > MAX_NAME_LEN {
        return Err(invalid(format!(
            "file name {name:?} is longer than {MAX_NAME_LEN} UTF-16 units after decomposition"
        )));
    }
    Ok(units)
}

/// Converts a catalog name back to a POSIX file name.
pub fn from_hfs_name(units: &[u16]) -> String {
    let swapped: Vec<u16> = units
        .iter()
        .map(|&u| match u {
            0x2F => 0x3A,
            0x3A => 0x2F,
            u => u,
        })
        .collect();
    String::from_utf16_lossy(&swapped)
}

/// Folds one UTF-16 code unit the way HFS+ catalog ordering does. Zero means the
/// unit is ignored.
///
/// The mapping is the simple lowercase mapping of Unicode 2.0, without
/// characters that have a canonical decomposition (names are stored decomposed)
/// and without the circled letters. It is part of the disk format, so it must
/// not follow later Unicode versions.
#[inline]
fn fold(c: u16) -> u16 {
    if (0x61..0xC0).contains(&c) {
        return c;
    }
    match c {
        // NUL sorts last.
        0 => 0xFFFF,
        // Ignored: joiners, directional marks and the byte order mark.
        0x200C..=0x200F | 0x202A..=0x202E | 0x206A..=0x206F | 0xFEFF => 0,

        // Latin
        0x41..=0x5A | 0xC6 | 0xD0 | 0xD8 | 0xDE => c + 32,
        0x0110 | 0x0126 | 0x0132 | 0x013F | 0x0141 | 0x014A | 0x0152 | 0x0166 => c + 1,
        0x0182 | 0x0184 | 0x0187 | 0x018B | 0x0191 | 0x0198 | 0x01A2 | 0x01A4 => c + 1,
        0x01A7 | 0x01AC | 0x01B3 | 0x01B5 | 0x01B8 | 0x01BC | 0x01E4 => c + 1,
        0x0181 => 0x0253,
        0x0186 => 0x0254,
        0x0189 | 0x018A | 0x0193 => c + 205,
        0x018E => 0x01DD,
        0x018F => 0x0259,
        0x0190 => 0x025B,
        0x0194 => 0x0263,
        0x0196 | 0x019C => c + 211,
        0x0197 => 0x0268,
        0x019D => 0x0272,
        0x019F => 0x0275,
        0x01A9 | 0x01AE => c + 218,
        0x01B1 | 0x01B2 => c + 217,
        0x01B7 => 0x0292,
        // Digraphs: upper case and title case both fold to lower case.
        0x01C4 | 0x01C7 | 0x01CA | 0x01F1 => c + 2,
        0x01C5 | 0x01C8 | 0x01CB | 0x01F2 => c + 1,

        // Greek and Coptic
        0x0391..=0x03A1 | 0x03A3..=0x03A9 => c + 32,
        0x03E2..=0x03EE if c.is_multiple_of(2) => c + 1,

        // Cyrillic
        0x0403 | 0x0407 | 0x040C..=0x040E | 0x0419 => c,
        0x0402..=0x040F => c + 80,
        0x0410..=0x042F => c + 32,
        0x0460..=0x0474 | 0x0478..=0x0480 | 0x0490..=0x04BE if c.is_multiple_of(2) => c + 1,
        0x04C3 | 0x04C7 | 0x04CB => c + 1,

        // Armenian and Georgian
        0x0531..=0x0556 | 0x10A0..=0x10C5 => c + 48,
        // Roman numerals
        0x2160..=0x216F => c + 16,
        // Fullwidth Latin
        0xFF21..=0xFF3A => c + 32,
        _ => c,
    }
}

/// Iterator over the case-folded, non-ignorable code units of a name.
fn folded(s: &[u16]) -> impl Iterator<Item = u16> + '_ {
    s.iter().map(|&c| fold(c)).filter(|&c| c != 0)
}

/// Apple's `FastUnicodeCompare`: case-insensitive ordering used by HFS+.
pub fn fast_unicode_compare(a: &[u16], b: &[u16]) -> Ordering {
    folded(a).cmp(folded(b))
}

/// Binary ordering used by case-sensitive HFSX volumes.
pub fn binary_compare(a: &[u16], b: &[u16]) -> Ordering {
    a.cmp(b)
}

/// The key that two names share exactly when they compare equal under
/// `FastUnicodeCompare`.
pub fn fold_key(s: &[u16]) -> Vec<u16> {
    folded(s).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    #[test]
    fn case_insensitive() {
        assert_eq!(fast_unicode_compare(&u("ABC"), &u("abc")), Ordering::Equal);
        assert_eq!(fast_unicode_compare(&u("abc"), &u("abd")), Ordering::Less);
        assert_eq!(fast_unicode_compare(&u("ab"), &u("abc")), Ordering::Less);
        assert_eq!(fast_unicode_compare(&u(""), &u("a")), Ordering::Less);
        // Greek capital sigma vs small sigma
        assert_eq!(
            fast_unicode_compare(&u("\u{03A3}"), &u("\u{03C3}")),
            Ordering::Equal
        );
        // NUL sorts after everything (maps to 0xFFFF)
        assert_eq!(fast_unicode_compare(&[0], &u("z")), Ordering::Greater);
        // Ignorable characters (ZERO WIDTH JOINER) are skipped
        assert_eq!(
            fast_unicode_compare(&u("a\u{200D}b"), &u("ab")),
            Ordering::Equal
        );
        // underscore (0x5F) sorts after letters once they fold to lowercase? No:
        // 'B' folds to 'b' (0x62) which is > '_' (0x5F).
        assert_eq!(fast_unicode_compare(&u("_"), &u("B")), Ordering::Less);
        assert_eq!(binary_compare(&u("_"), &u("B")), Ordering::Greater);
    }

    /// The folding is part of the disk format. This checksum covers all 65536
    /// code units, and macOS accepts the resulting order (`fsck_hfs` in
    /// `scripts/conformance.sh`), so any change here breaks volumes.
    #[test]
    fn folding_never_changes() {
        let bytes: Vec<u8> = (0..=u16::MAX).flat_map(|c| fold(c).to_le_bytes()).collect();
        assert_eq!(crc32fast::hash(&bytes), 0xCE7A_8C53);
    }

    #[test]
    fn names() {
        assert_eq!(to_hfs_name("a:b").unwrap(), u("a/b"));
        assert_eq!(from_hfs_name(&u("a/b")), "a:b");
        // é decomposes to e + combining acute
        assert_eq!(to_hfs_name("\u{e9}").unwrap(), vec![0x65, 0x301]);
        // CJK compatibility ideographs are left alone
        assert_eq!(to_hfs_name("\u{F900}").unwrap(), vec![0xF900]);
        // Hangul syllables are decomposed
        assert_eq!(to_hfs_name("\u{AC00}").unwrap(), vec![0x1100, 0x1161]);
        assert!(to_hfs_name("").is_err());
        assert!(to_hfs_name(&"x".repeat(256)).is_err());
        assert!(to_hfs_name(&"x".repeat(255)).is_ok());
    }
}
