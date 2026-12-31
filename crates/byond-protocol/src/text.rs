//! Text as the server sends it.

/// A string of the wire. DM's `\improper`, `\proper` and the like are the byte ff and one that says which;
/// they tell the server how to put the name into a sentence and are not shown.
pub fn plain(b: &[u8]) -> String {
    let mut out = Vec::with_capacity(b.len());
    let mut rest = b.iter();
    while let Some(&c) = rest.next() {
        if c == 0xff {
            rest.next();
        } else {
            out.push(c);
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    #[test]
    fn macros_are_not_shown() {
        assert_eq!(super::plain(b"\xff\x16Electropack"), "Electropack");
        assert_eq!(super::plain("caf\u{e9} \u{2014}".as_bytes()), "caf\u{e9} \u{2014}");
        assert_eq!(super::plain(b"end\xff"), "end");
    }
}
