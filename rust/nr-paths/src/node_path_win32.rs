//! Node v24 `path.win32` string operations.
//!
//! The JavaScript source is `lib/path.js` lines 65-154 (v24.x):
//! `normalizeString`, `isWindowsReservedName`, and related predicates.

const RESERVED: [&str; 28] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9", "COM¹", "COM²",
    "COM³", "LPT¹", "LPT²", "LPT³",
];

fn is_path_separator(code: u8) -> bool {
    code == b'/' || code == b'\\'
}

fn is_posix_path_separator(code: u8) -> bool {
    code == b'/'
}

fn is_windows_device_root(code: u8) -> bool {
    code.is_ascii_alphabetic()
}

fn is_windows_reserved_name(path: &str, colon_index: usize) -> bool {
    let device = path.get(..colon_index).unwrap_or("").to_ascii_uppercase();
    RESERVED.iter().any(|name| *name == device)
}

// Port of Node lib/path.js v24.x lines 91-154. All boundaries found here are
// ASCII separators/dots, so UTF-8 byte slicing is equivalent to UTF-16 code
// units. Lengths compared with Node's numeric constants therefore refer to
// ASCII segments (not arbitrary Unicode byte lengths).
fn normalize_string(
    path: &str,
    allow_above_root: bool,
    separator: u8,
    separator_fn: fn(u8) -> bool,
) -> String {
    let bytes = path.as_bytes();
    let mut res = String::new();
    let mut last_segment_length = 0usize;
    let mut last_slash: isize = -1;
    let mut dots = 0i32;
    let mut code = 0u8;
    for i in 0..=bytes.len() {
        if i < bytes.len() {
            code = bytes[i];
        } else if separator_fn(code) {
            break;
        } else {
            code = b'/';
        }
        if separator_fn(code) {
            if last_slash == i as isize - 1 || dots == 1 {
            } else if dots == 2 {
                if res.len() < 2
                    || last_segment_length != 2
                    || res.as_bytes().last() != Some(&b'.')
                    || res.as_bytes().get(res.len() - 2) != Some(&b'.')
                {
                    if res.len() > 2 {
                        let last_slash_index =
                            res.len() as isize - last_segment_length as isize - 1;
                        if last_slash_index == -1 {
                            res.clear();
                            last_segment_length = 0;
                        } else {
                            res.truncate(last_slash_index as usize);
                            let p = res.rfind(separator as char).unwrap_or(usize::MAX);
                            last_segment_length = if p == usize::MAX {
                                res.len()
                            } else {
                                res.len() - 1 - p
                            };
                        }
                        last_slash = i as isize;
                        dots = 0;
                        continue;
                    } else if !res.is_empty() {
                        res.clear();
                        last_segment_length = 0;
                        last_slash = i as isize;
                        dots = 0;
                        continue;
                    }
                }
                if allow_above_root {
                    if !res.is_empty() {
                        res.push(separator as char);
                    }
                    res.push_str("..");
                    last_segment_length = 2;
                }
            } else {
                let start = (last_slash + 1) as usize;
                if !res.is_empty() {
                    res.push(separator as char);
                }
                res.push_str(&path[start..i]);
                last_segment_length = i - start;
            }
            last_slash = i as isize;
            dots = 0;
        } else if code == b'.' && dots != -1 {
            dots += 1;
        } else {
            dots = -1;
        }
    }
    res
}

#[allow(clippy::collapsible_if)]
pub fn normalize(path: &str) -> String {
    let len = path.len();
    if len == 0 {
        return ".".to_owned();
    }
    let bytes = path.as_bytes();
    let mut root_end = 0usize;
    let mut device: Option<String> = None;
    let mut absolute = false;
    if len == 1 {
        return if is_posix_path_separator(bytes[0]) {
            "\\".to_owned()
        } else {
            path.to_owned()
        };
    }
    if is_path_separator(bytes[0]) {
        absolute = true;
        if is_path_separator(bytes[1]) {
            let mut j = 2usize;
            let mut last = j;
            while j < len && !is_path_separator(bytes[j]) {
                j += 1;
            }
            if j < len && j != last {
                let first = &path[last..j];
                last = j;
                while j < len && is_path_separator(bytes[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_path_separator(bytes[j]) {
                        j += 1;
                    }
                    if j == len || j != last {
                        if first == "." || first == "?" {
                            device = Some(format!("\\\\{first}"));
                            root_end = 4;
                            let colon = path.find(':').unwrap_or(len);
                            let possible = if colon >= 4 {
                                &path[4..=colon.min(len - 1)]
                            } else {
                                ""
                            };
                            if colon < len && is_windows_reserved_name(possible, possible.len() - 1)
                            {
                                device = Some(format!("\\\\?\\{possible}"));
                                root_end = 4 + possible.len();
                            }
                        } else if j == len {
                            return format!("\\\\{}\\{}\\", first, &path[last..]);
                        } else {
                            device = Some(format!("\\\\{}\\{}", first, &path[last..j]));
                            root_end = j;
                        }
                    }
                }
            }
        } else {
            root_end = 1;
        }
    } else {
        if let Some(colon) = path.find(':') {
            if colon > 0 {
                if is_windows_device_root(bytes[0]) && colon == 1 {
                    device = Some(path[..2].to_owned());
                    root_end = 2;
                    if len > 2 && is_path_separator(bytes[2]) {
                        absolute = true;
                        root_end = 3;
                    }
                } else if is_windows_reserved_name(path, colon) {
                    device = Some(path[..=colon].to_owned());
                    root_end = colon + 1;
                }
            }
        }
    }
    let mut tail = if root_end < len {
        normalize_string(&path[root_end..], !absolute, b'\\', is_path_separator)
    } else {
        String::new()
    };
    if tail.is_empty() && !absolute {
        tail.push('.');
    }
    if !tail.is_empty() && is_path_separator(bytes[len - 1]) {
        tail.push('\\');
    }
    if !absolute && device.is_none() && path.contains(':') {
        if tail.len() >= 2
            && is_windows_device_root(tail.as_bytes()[0])
            && tail.as_bytes()[1] == b':'
        {
            return format!(".\\{tail}");
        }
        let mut index = path.find(':');
        while let Some(i) = index {
            if i == len - 1 || is_path_separator(bytes[i + 1]) {
                return format!(".\\{tail}");
            }
            index = path[i + 1..].find(':').map(|n| i + 1 + n);
        }
    }
    let colon = path.find(':').unwrap_or(usize::MAX);
    if colon != usize::MAX && is_windows_reserved_name(path, colon) {
        return format!(".\\{}{}", device.as_deref().unwrap_or(""), tail);
    }
    match device {
        None => {
            if absolute {
                format!("\\{tail}")
            } else {
                tail
            }
        }
        Some(d) => {
            if absolute {
                format!("{d}\\{tail}")
            } else {
                format!("{d}{tail}")
            }
        }
    }
}

pub fn join(parts: &[&str]) -> String {
    let nonempty: Vec<&&str> = parts.iter().filter(|p| !p.is_empty()).collect();
    if nonempty.is_empty() {
        return ".".to_owned();
    }
    let first = nonempty[0];
    let mut joined = nonempty.iter().map(|p| **p).collect::<Vec<_>>().join("\\");
    let mut count = 0usize;
    let mut replace = true;
    if first
        .as_bytes()
        .first()
        .is_some_and(|c| is_path_separator(*c))
    {
        count = 1;
        if first.len() > 1 && is_path_separator(first.as_bytes()[1]) {
            count = 2;
            if first.len() > 2 {
                if is_path_separator(first.as_bytes()[2]) {
                    count += 1;
                } else {
                    replace = false;
                }
            }
        }
    }
    if replace {
        while count < joined.len() && is_path_separator(joined.as_bytes()[count]) {
            count += 1;
        }
        if count >= 2 {
            joined = format!("\\{}", &joined[count..]);
        }
    }
    let mut part = String::new();
    let mut pieces = Vec::new();
    for c in joined.chars() {
        if c == '\\' {
            if !part.is_empty() {
                pieces.push(std::mem::take(&mut part));
            }
        } else {
            part.push(c);
        }
    }
    if !part.is_empty() {
        pieces.push(part);
    }
    if pieces
        .iter()
        .any(|p| p.find(':').is_some_and(|i| is_windows_reserved_name(p, i)))
    {
        return joined.replace('/', "\\");
    }
    normalize(&joined)
}
