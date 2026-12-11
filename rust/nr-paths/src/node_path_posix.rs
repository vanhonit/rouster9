//! Node v24 `path.posix.join` / `path.posix.normalize` (lib/path.js), as string functions.
//!
//! Node walks UTF-16 code units; this port walks UTF-8 bytes. Every byte it compares or cuts at
//! (`/`, `.`) is ASCII, so slices land on char boundaries. The one length compared with a
//! number, `last_segment_length != 2`, only matters together with "the result ends in `..`",
//! which holds only for the segment `..` itself, whose length is 2 in both encodings.

/// `normalizeString(path, allowAboveRoot, '/', isPosixPathSeparator)`.
fn normalize_string(path: &str, allow_above_root: bool) -> String {
    let bytes = path.as_bytes();
    let mut res = String::new();
    let mut last_segment_length: usize = 0;
    let mut last_slash: isize = -1;
    let mut dots: i32 = 0;
    let mut code: u8 = 0;
    let mut i: usize = 0;
    while i <= bytes.len() {
        if i < bytes.len() {
            code = bytes[i];
        } else if code == b'/' {
            break;
        } else {
            code = b'/';
        }
        if code == b'/' {
            let idx = i as isize;
            if last_slash == idx - 1 || dots == 1 {
                // NOOP
            } else if dots == 2 {
                if res.len() < 2 || last_segment_length != 2 || !res.ends_with("..") {
                    if res.len() > 2 {
                        match res.rfind('/') {
                            None => {
                                res.clear();
                                last_segment_length = 0;
                            }
                            Some(last_slash_index) => {
                                res.truncate(last_slash_index);
                                // `res.length - 1 - res.lastIndexOf('/')` (-1 gives length).
                                last_segment_length = match res.rfind('/') {
                                    Some(p) => res.len() - 1 - p,
                                    None => res.len(),
                                };
                            }
                        }
                        last_slash = idx;
                        dots = 0;
                        i += 1;
                        continue;
                    } else if !res.is_empty() {
                        res.clear();
                        last_segment_length = 0;
                        last_slash = idx;
                        dots = 0;
                        i += 1;
                        continue;
                    }
                }
                if allow_above_root {
                    res.push_str(if res.is_empty() { ".." } else { "/.." });
                    last_segment_length = 2;
                }
            } else {
                let start = (last_slash + 1) as usize;
                if !res.is_empty() {
                    res.push('/');
                }
                res.push_str(&path[start..i]);
                last_segment_length = i - start;
            }
            last_slash = idx;
            dots = 0;
        } else if code == b'.' && dots != -1 {
            dots += 1;
        } else {
            dots = -1;
        }
        i += 1;
    }
    res
}

/// `path.posix.normalize`.
pub fn normalize(path: &str) -> String {
    if path.is_empty() {
        return ".".into();
    }
    let is_absolute = path.starts_with('/');
    let trailing_separator = path.ends_with('/');
    let mut out = normalize_string(path, !is_absolute);
    if out.is_empty() {
        if is_absolute {
            return "/".into();
        }
        return if trailing_separator {
            "./".into()
        } else {
            ".".into()
        };
    }
    if trailing_separator {
        out.push('/');
    }
    if is_absolute { format!("/{out}") } else { out }
}

/// `path.posix.join(...parts)`.
pub fn join(parts: &[&str]) -> String {
    let kept: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    if kept.is_empty() {
        return ".".into();
    }
    normalize(&kept.join("/"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // node -p 'const p=require("path").posix; JSON.stringify([p.join("./rel/../data","db"),
    //   p.join("","x"), p.join("a/","b/"), p.join("/a//b/../","db"), p.join("../..","x"),
    //   p.join("/..","x"), p.join(""), p.join("a/b/c/../../.."), p.join("é/..", "日本"),
    //   p.join("a/..b", ".c"), p.join("./"), p.join("a/b/../../../c/")])'
    #[test]
    fn join_matches_node() {
        let cases: [(&[&str], &str); 12] = [
            (&["./rel/../data", "db"], "data/db"),
            (&["", "x"], "x"),
            (&["a/", "b/"], "a/b/"),
            (&["/a//b/../", "db"], "/a/db"),
            (&["../..", "x"], "../../x"),
            (&["/..", "x"], "/x"),
            (&[""], "."),
            (&["a/b/c/../../.."], "."),
            (&["é/..", "日本"], "日本"),
            (&["a/..b", ".c"], "a/..b/.c"),
            (&["./"], "./"),
            (&["a/b/../../../c/"], "../c/"),
        ];
        for (parts, want) in cases {
            assert_eq!(join(parts), want, "{parts:?}");
        }
    }
}
