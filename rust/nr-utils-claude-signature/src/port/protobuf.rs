const VARINT: u8 = 0;
const FIXED64: u8 = 1;
const BYTES: u8 = 2;
const FIXED32: u8 = 5;

fn varint(buf: &[u8], mut at: usize) -> Result<(u64, usize), ()> {
    let mut value = 0u64;
    for shift in (0..70).step_by(7) {
        let byte = *buf.get(at).ok_or(())?;
        at += 1;
        value |= u64::from(byte & 0x7f) << shift;
        if byte < 0x80 {
            return Ok((value, at));
        }
    }
    Err(())
}

fn walk<F: FnMut(u64, u8, &[u8], u64)>(buf: &[u8], mut visit: F) -> Result<(), ()> {
    let mut at = 0;
    while at < buf.len() {
        let (tag, next) = varint(buf, at)?;
        at = next;
        let num = tag >> 3;
        let kind = (tag & 7) as u8;
        if num < 1 {
            return Err(());
        }
        match kind {
            VARINT => {
                let (value, next) = varint(buf, at)?;
                visit(num, kind, &[], value);
                at = next;
            }
            BYTES => {
                let (len, next) = varint(buf, at)?;
                let end = next.checked_add(len as usize).ok_or(())?;
                let bytes = buf.get(next..end).ok_or(())?;
                visit(num, kind, bytes, 0);
                at = end;
            }
            FIXED64 | FIXED32 => {
                let size = if kind == FIXED64 { 8 } else { 4 };
                at = at.checked_add(size).ok_or(())?;
                if at > buf.len() {
                    return Err(());
                }
                visit(num, kind, &[], 0);
            }
            _ => return Err(()),
        }
    }
    Ok(())
}

fn utf8(bytes: &[u8]) -> Result<&str, ()> {
    std::str::from_utf8(bytes).map_err(|_| ())
}

pub fn inspect(decoded: &[u8]) -> Result<(), ()> {
    if decoded.first() != Some(&8) {
        return Err(());
    }
    let mut version = 0u64;
    let mut container: Option<Vec<u8>> = None;
    walk(decoded, |num, kind, value, number| match num {
        1 if kind == VARINT => version = number,
        2 if kind == BYTES => container = Some(value.to_vec()),
        _ => {}
    })?;
    let container = container.ok_or(())?;
    let mut channel: Option<Vec<u8>> = None;
    let mut container_sig = 0;
    walk(&container, |num, kind, value, _| {
        if num == 1 && kind == BYTES {
            channel = Some(value.to_vec());
        }
        if num == 5 && kind == BYTES {
            container_sig = value.len();
        }
    })?;
    let channel = channel.ok_or(())?;
    let mut id = false;
    let mut signature = false;
    let mut model = false;
    let mut block = String::new();
    walk(&channel, |num, kind, value, _| match num {
        1 if kind == VARINT => id = true,
        5 if kind == BYTES && !value.is_empty() => signature = true,
        6 if kind == BYTES => model = utf8(value).is_ok_and(|s| s.starts_with("claude-")),
        8 if kind == BYTES => block = utf8(value).unwrap_or("").to_string(),
        11 if kind == BYTES => id = uuid(utf8(value).unwrap_or("")),
        _ => {}
    })?;
    let caqs = version >= 4;
    if !signature && caqs && container_sig > 0 {
        signature = true;
    }
    if !id
        || !signature
        || (!caqs && !model)
        || (caqs && block != "thinking" && block != "narration")
    {
        return Err(());
    }
    Ok(())
}

fn uuid(s: &str) -> bool {
    s.len() == 36
        && [8, 13, 18, 23].iter().all(|&i| s.as_bytes()[i] == b'-')
        && s.bytes()
            .enumerate()
            .all(|(i, c)| i == 8 || i == 13 || i == 18 || i == 23 || c.is_ascii_hexdigit())
}
