use super::CookieAction;
use std::time::{Duration, UNIX_EPOCH};

pub fn serialize(action: &CookieAction) -> String {
    match action {
        CookieAction::Delete { name } => {
            format!("{name}=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT")
        }
        CookieAction::Set {
            name,
            value,
            expires_ms,
            max_age,
            secure,
        } => {
            let expires = UNIX_EPOCH
                .checked_add(Duration::from_millis(*expires_ms as u64))
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| {
                    let secs = d.as_secs();
                    let days = secs / 86400;
                    let rem = secs % 86400;
                    let (y, m, day) = civil(days as i64);
                    let h = rem / 3600;
                    let min = (rem % 3600) / 60;
                    let s = rem % 60;
                    format!(
                        "{}, {:02} {} {:04} {:02}:{:02}:{:02} GMT",
                        ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
                            [((days + 4) % 7) as usize],
                        day,
                        [
                            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct",
                            "Nov", "Dec"
                        ][m as usize - 1],
                        y,
                        h,
                        min,
                        s
                    )
                })
                .unwrap_or_else(|| "Thu, 01 Jan 1970 00:00:00 GMT".into());
            let secure_part = if *secure { "; Secure" } else { "" };
            format!(
                "{name}={value}; Path=/; Expires={expires}; Max-Age={max_age}{secure_part}; HttpOnly; SameSite=lax"
            )
        }
    }
}
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    (y + if m <= 2 { 1 } else { 0 }, m as u32, d as u32)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deletion() {
        assert_eq!(
            serialize(&CookieAction::Delete { name: "x" }),
            "x=; Path=/; Expires=Thu, 01 Jan 1970 00:00:00 GMT"
        );
    }
}
