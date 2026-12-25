//! The decoder of the event stream, byte by byte; the events themselves are compared with the
//! original in rust/testkit/media-diff.mjs.

use super::*;

fn decode(chunks: &[&[u8]]) -> String {
    let mut decoder = Utf8Stream::new();
    chunks.iter().map(|chunk| decoder.push(chunk)).collect()
}

#[test]
fn a_character_cut_between_chunks_survives() {
    let text = "mèo 漢 😀";
    for cut in 0..=text.len() {
        let (first, second) = text.as_bytes().split_at(cut);
        assert_eq!(decode(&[first, second]), text, "{cut}");
    }
}

#[test]
fn an_unfinished_character_at_the_end_is_not_answered() {
    assert_eq!(decode(&[b"a\xC3"]), "a");
}

#[test]
fn only_the_first_byte_order_mark_is_dropped() {
    let mark = "\u{FEFF}".as_bytes();
    assert_eq!(decode(&[mark, b"a", mark]), "a\u{FEFF}");
    assert_eq!(decode(&[&mark[..2], &mark[2..], b"a"]), "a");
}

#[test]
fn bad_bytes_are_replaced_as_the_standard_library_does() {
    for bytes in [
        b"\xFFhi\xC2A".as_slice(),
        b"\xE0\x80\x80.",
        b"\xED\xA0\x80.",
        b"\xF0\x9F\x98.",
        b"\xF0\x9F.",
        b"\xE6\xBC.",
        b"\xF5\x80.",
        b"\xF4\x90\x80\x80.",
    ] {
        assert_eq!(
            decode(&[bytes]),
            String::from_utf8_lossy(bytes),
            "{bytes:?}"
        );
        // The same bytes one at a time.
        let single: Vec<&[u8]> = bytes.chunks(1).collect();
        assert_eq!(decode(&single), String::from_utf8_lossy(bytes), "{bytes:?}");
    }
}
