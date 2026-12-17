//! FILETIME do Windows (intervalos de 100 ns desde 1601-01-01 UTC) e conversão para data civil.

use std::fmt;

const TICKS_PER_SEC: u64 = 10_000_000;
/// Segundos entre 1601-01-01 e 1970-01-01.
const EPOCH_DIFF_SECS: i64 = 11_644_473_600;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default)]
pub struct FileTime(pub u64);

impl FileTime {
    pub fn is_zero(self) -> bool {
        self.0 == 0
    }

    /// Segundos desde a época Unix (pode ser negativo).
    pub fn unix_seconds(self) -> i64 {
        (self.0 / TICKS_PER_SEC) as i64 - EPOCH_DIFF_SECS
    }

    /// Nanossegundos dentro do segundo.
    pub fn subsec_nanos(self) -> u32 {
        ((self.0 % TICKS_PER_SEC) * 100) as u32
    }

    pub fn to_utc(self) -> DateTimeUtc {
        let secs = self.unix_seconds();
        let days = secs.div_euclid(86_400);
        let rem = secs.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        DateTimeUtc {
            year,
            month,
            day,
            hour: (rem / 3600) as u8,
            minute: ((rem % 3600) / 60) as u8,
            second: (rem % 60) as u8,
        }
    }

    /// Meia-noite UTC do dia informado. `None` para datas inválidas ou anteriores a 1601.
    pub fn from_ymd(year: i64, month: u32, day: u32) -> Option<FileTime> {
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
            return None;
        }
        let days = days_from_civil(year, month, day);
        let secs = days.checked_mul(86_400)?.checked_add(EPOCH_DIFF_SECS)?;
        if secs < 0 {
            return None;
        }
        (secs as u64).checked_mul(TICKS_PER_SEC).map(FileTime)
    }

    /// Data plausível para um sistema de arquivos real (1980 a 2100).
    pub fn plausible(self) -> bool {
        const MIN: u64 = 119_600_064_000_000_000; // 1980-01-01
        const MAX: u64 = 157_469_184_000_000_000; // 2100-01-01
        (MIN..MAX).contains(&self.0)
    }
}

impl fmt::Display for FileTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_zero() {
            write!(f, "-")
        } else {
            write!(f, "{}", self.to_utc())
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DateTimeUtc {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl fmt::Display for DateTimeUtc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

/// Dias desde 1970-01-01 → (ano, mês, dia). Algoritmo de Howard Hinnant.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// (ano, mês, dia) → dias desde 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoca_unix() {
        let ft = FileTime(116_444_736_000_000_000);
        assert_eq!(ft.unix_seconds(), 0);
        assert_eq!(ft.to_string(), "1970-01-01 00:00:00");
    }

    #[test]
    fn ida_e_volta() {
        for &(y, m, d) in &[(1601, 1, 1), (2000, 2, 29), (2026, 12, 16), (2099, 12, 31)] {
            let ft = FileTime::from_ymd(y, m, d).unwrap();
            let c = ft.to_utc();
            assert_eq!((c.year, c.month, c.day), (y, m, d));
        }
        assert_eq!(FileTime::from_ymd(1601, 1, 1).unwrap().0, 0);
        assert!(FileTime::from_ymd(1600, 12, 31).is_none());
        assert!(FileTime::from_ymd(2026, 13, 1).is_none());
    }

    #[test]
    fn plausibilidade() {
        assert!(FileTime::from_ymd(2026, 12, 16).unwrap().plausible());
        assert!(!FileTime(0).plausible());
        assert!(!FileTime(u64::MAX).plausible());
        assert_eq!(
            FileTime::from_ymd(1980, 1, 1).unwrap().0,
            119_600_064_000_000_000
        );
        assert_eq!(
            FileTime::from_ymd(2100, 1, 1).unwrap().0,
            157_469_184_000_000_000
        );
    }
}
