//! Cuánto escuchas: segundos por día y hora, guardados solo en este PC (`stats.json`).
//!
//! Está apagado hasta que el usuario lo activa: las normas de Spotify para desarrolladores no
//! permiten llevar estadísticas de uso. Por eso tampoco se apunta qué suena, solo cuánto, se
//! olvida lo de hace más de un año y se borra todo al cerrar sesión. Cada servicio lleva su cuenta.

use crate::config::{load_json, remove_data, save_compact, Service};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// Días que se recuerdan.
const KEEP: i32 = 366;
/// Un hueco mayor entre dos avisos es que el PC estuvo suspendido: no se cuenta.
const GAP: Duration = Duration::from_secs(120);
/// Se escribe en disco como mucho una vez por minuto.
const SAVE_EVERY: u32 = 60;
/// Un día cuenta para la racha a partir de aquí.
const DAY_MIN: u32 = 60;

/// Segundos por hora de un día.
type Hours = BTreeMap<u8, u32>;

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Stats {
    days: BTreeMap<i32, Hours>,
    #[serde(skip)]
    of: Service,
    /// Último aviso, si entonces sonaba música.
    #[serde(skip)]
    last: Option<Instant>,
    /// Resto por debajo de un segundo.
    #[serde(skip)]
    rest: Duration,
    #[serde(skip)]
    unsaved: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Span {
    Week,
    Month,
    Year,
}

/// Una columna de la gráfica.
#[derive(PartialEq, Debug)]
pub struct Bar {
    /// Primer día que cubre.
    pub day: i32,
    pub secs: u32,
}

fn file(of: Service) -> &'static str {
    match of {
        Service::Spotify => "stats.json",
        Service::Youtube => "stats-youtube.json",
    }
}

impl Stats {
    pub fn load(of: Service) -> Self {
        Self { of, ..load_json(file(of)) }
    }

    /// Se llama a menudo; suma lo que haya pasado desde la vez anterior si sonaba música.
    pub fn tick(&mut self, playing: bool, now: Instant, (day, hour): (i32, u8)) {
        let gap = self.last.map_or(Duration::ZERO, |l| now.saturating_duration_since(l));
        self.last = playing.then_some(now);
        if gap > Duration::ZERO && gap <= GAP {
            self.rest += gap;
            let secs = self.rest.as_secs() as u32;
            if secs > 0 {
                self.rest -= Duration::from_secs(secs as u64);
                *self.days.entry(day).or_default().entry(hour).or_default() += secs;
                self.unsaved += secs;
            }
        }
        if self.unsaved >= SAVE_EVERY || (!playing && self.unsaved > 0) {
            self.days.retain(|d, _| *d > day - KEEP);
            self.save();
        }
    }

    /// Al cerrar la app se guarda lo que faltara.
    pub fn finish(&mut self) {
        if self.unsaved > 0 {
            self.save();
        }
    }

    fn save(&mut self) {
        self.unsaved = 0;
        save_compact(file(self.of), self);
    }

    pub fn clear(&mut self) {
        *self = Self { of: self.of, ..Self::default() };
        remove_data(file(self.of));
    }

    /// Lo de los dos servicios junto, para enseñarlo.
    pub fn sum(&self, other: Option<&Self>) -> Self {
        let mut all = Self { of: self.of, days: self.days.clone(), ..Self::default() };
        for (day, hours) in other.iter().flat_map(|o| &o.days) {
            let to = all.days.entry(*day).or_default();
            hours.iter().for_each(|(h, s)| *to.entry(*h).or_default() += s);
        }
        all
    }

    pub fn is_empty(&self) -> bool {
        self.days.is_empty()
    }

    fn secs(&self, day: i32) -> u32 {
        self.days.get(&day).map_or(0, |h| h.values().sum())
    }

    /// Días seguidos escuchando. Hoy no la rompe hasta que se acaba.
    pub fn streak(&self, today: i32) -> u32 {
        let on = |d: i32| self.secs(d) >= DAY_MIN;
        let from = if on(today) { today } else { today - 1 };
        (0..KEEP).take_while(|i| on(from - i)).count() as u32
    }

    /// Columnas de la gráfica: días, o meses si es un año.
    pub fn bars(&self, span: Span, today: i32) -> Vec<Bar> {
        let days = |n: i32| (today - n + 1..=today).map(|day| Bar { day, secs: self.secs(day) }).collect();
        match span {
            Span::Week => days(7),
            Span::Month => days(30),
            Span::Year => {
                let (y, m, _) = civil(today);
                (0..12)
                    .rev()
                    .map(|back| {
                        let n = y * 12 + m as i32 - 1 - back;
                        let first = |n: i32| days_from_civil(n.div_euclid(12), n.rem_euclid(12) as u32 + 1, 1);
                        Bar { day: first(n), secs: self.days.range(first(n)..first(n + 1)).flat_map(|(_, h)| h.values()).sum() }
                    })
                    .collect()
            }
        }
    }

    /// Segundos en cada hora del día, sumando todo el periodo.
    pub fn hours(&self, span: Span, today: i32) -> [u32; 24] {
        let from = self.bars(span, today).first().map_or(today, |b| b.day);
        let mut out = [0; 24];
        for (h, s) in self.days.range(from..=today).flat_map(|(_, h)| h) {
            out[*h as usize % 24] += s;
        }
        out
    }
}


// ── Calendario ──

const MONTHS: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sep", "oct", "nov", "dic"];
const WEEK: [&str; 7] = ["lun", "mar", "mié", "jue", "vie", "sáb", "dom"];

pub fn month_name(day: i32) -> &'static str {
    MONTHS[civil(day).1 as usize - 1]
}
/// El 1 de enero de 1970 (día 0) fue jueves.
pub fn weekday(day: i32) -> &'static str {
    WEEK[(day + 3).rem_euclid(7) as usize]
}
/// «28 dic»
pub fn short_date(day: i32) -> String {
    format!("{} {}", civil(day).2, month_name(day))
}

/// «3 h 20 min», «45 min»
pub fn duration(secs: u32) -> String {
    let m = secs / 60;
    match (m / 60, m % 60) {
        (0, 0) if secs > 0 => "menos de 1 min".into(),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// Días desde 1970 de una fecha, y al revés (algoritmo de Howard Hinnant).
fn days_from_civil(y: i32, m: u32, d: u32) -> i32 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((m as i32 + 9) % 12) + 2) / 5 + d as i32 - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
fn civil(day: i32) -> (i32, u32, u32) {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i32::from(m <= 2), m as u32, (doy - (153 * mp + 2) / 5 + 1) as u32)
}

/// Día y hora de ahora en este PC.
#[cfg(windows)]
pub fn local_now() -> (i32, u8) {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    (days_from_civil(t.wYear as i32, t.wMonth as u32, t.wDay as u32), t.wHour as u8)
}
#[cfg(not(windows))]
pub fn local_now() -> (i32, u8) {
    let s = crate::config::now_secs();
    ((s / 86_400) as i32, (s / 3600 % 24) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 28 de diciembre de 2026, lunes.
    const TODAY: i32 = 20_815;

    fn with(days: &[(i32, u8, u32)]) -> Stats {
        let mut s = Stats::default();
        for (d, h, n) in days {
            *s.days.entry(*d).or_default().entry(*h).or_default() += n;
        }
        s
    }

    #[test]
    fn knows_the_calendar() {
        assert_eq!(civil(TODAY), (2026, 12, 28));
        assert_eq!((weekday(TODAY), short_date(TODAY).as_str()), ("lun", "28 dic"));
        assert_eq!(civil(days_from_civil(2028, 2, 29)), (2028, 2, 29));
        for d in (-800..40_000).step_by(13) {
            let (y, m, dd) = civil(d);
            assert_eq!(days_from_civil(y, m, dd), d);
        }
    }

    #[test]
    fn counts_only_while_playing() {
        let mut s = Stats::default();
        let t = Instant::now();
        let at = |ms: u64| t + Duration::from_millis(ms);
        s.tick(true, at(0), (TODAY, 9));
        s.tick(true, at(1_500), (TODAY, 9));
        s.tick(true, at(3_000), (TODAY, 10));
        assert_eq!(s.days[&TODAY], Hours::from([(9, 1), (10, 2)]), "los restos no se pierden");
        s.last = None; // en pausa
        s.tick(true, at(60_000), (TODAY, 10));
        s.tick(true, at(9_000_000), (TODAY, 12));
        assert_eq!(s.secs(TODAY), 3, "ni la pausa ni el PC suspendido cuentan");

    }

    #[test]
    fn sums_two_services() {
        let s = with(&[(TODAY, 9, 40), (TODAY - 1, 9, 5)]).sum(Some(&with(&[(TODAY, 9, 20), (TODAY, 10, 7)])));
        assert_eq!((s.secs(TODAY), s.secs(TODAY - 1), s.days[&TODAY][&9]), (67, 5, 60));
    }

    #[test]
    fn counts_the_streak() {
        let s = with(&[(TODAY - 1, 9, 600), (TODAY - 2, 9, 600), (TODAY - 3, 9, 20), (TODAY - 4, 9, 600)]);
        assert_eq!(s.streak(TODAY), 2, "hoy aún puede seguir");
        assert_eq!(s.streak(TODAY + 1), 0);
        assert_eq!(with(&[(TODAY, 1, 60), (TODAY - 1, 1, 60)]).streak(TODAY), 2);
    }

    #[test]
    fn groups_by_span() {
        let s = with(&[(TODAY, 21, 100), (TODAY - 6, 8, 50), (TODAY - 7, 8, 1000), (days_from_civil(2026, 1, 31), 3, 7), (days_from_civil(2025, 12, 31), 3, 9)]);
        let week = s.bars(Span::Week, TODAY);
        assert_eq!((week.len(), week[0].secs, week[6].secs), (7, 50, 100));
        assert_eq!(s.hours(Span::Week, TODAY)[8], 50);
        let year = s.bars(Span::Year, TODAY);
        assert_eq!((year.len(), year[0].secs, year[11].secs), (12, 7, 1150));
        assert_eq!((month_name(year[0].day), month_name(year[11].day)), ("ene", "dic"));
        assert_eq!(s.hours(Span::Year, TODAY)[3], 7, "lo del año pasado queda fuera");
    }

    #[test]
    fn says_durations() {
        assert_eq!([0, 30, 60, 3600, 12_000].map(duration), ["0 min", "menos de 1 min", "1 min", "1 h", "3 h 20 min"]);
    }
}
