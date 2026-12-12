use crate::config::WeeklySchedule;
use jiff::{civil::Time, civil::Weekday, ZonedDateTime};

pub struct SeasonalityEngine {
    schedule: WeeklySchedule,
}

impl SeasonalityEngine {
    pub fn new(schedule: WeeklySchedule) -> Self {
        Self { schedule }
    }

    pub fn get_occupancy(&self, time: ZonedDateTime) -> f64 {
        let is_weekend = time.weekday() == Weekday::Saturday || time.weekday() == Weekday::Sunday;
        let day_schedule = if is_weekend {
            &self.schedule.weekend_occupancy
        } else {
            &self.schedule.weekday_occupancy
        };

        if day_schedule.is_empty() {
            return 0.0;
        }

        let current_time_mins = time.hour() as u32 * 60 + time.minute() as u32;

        // Find the right interval
        let mut prev_val = day_schedule[0].value;
        let mut prev_time = self.parse_time_mins(&day_schedule[0].time);

        if current_time_mins < prev_time {
            return prev_val; // Before the first schedule point
        }

        for point in day_schedule.iter().skip(1) {
            let next_time = self.parse_time_mins(&point.time);
            let next_val = point.value;

            if current_time_mins <= next_time {
                // Linear interpolation
                let fraction =
                    (current_time_mins - prev_time) as f64 / (next_time - prev_time) as f64;
                return prev_val + fraction * (next_val - prev_val);
            }

            prev_time = next_time;
            prev_val = next_val;
        }

        prev_val // After the last schedule point
    }

    fn parse_time_mins(&self, time_str: &str) -> u32 {
        // Both chrono and jiff reject "24:00"; the old unwrap_or_default() yielded 00:00, so
        // unwrap_or(0) keeps the same result for out-of-range times.
        Time::strptime("%H:%M", time_str)
            .map(|nt| nt.hour() as u32 * 60 + nt.minute() as u32)
            .unwrap_or(0)
    }

    pub fn get_outside_temp(&self, time: ZonedDateTime) -> f64 {
        // Mock outside temp: peaks 35°C at 2 PM, troughs 25°C at 4 AM
        let hour = time.hour() as f64 + (time.minute() as f64 / 60.0);
        let base_temp = 30.0;
        let amplitude = 5.0;
        base_temp + amplitude * ((hour - 14.0) * std::f64::consts::PI / 12.0).cos()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TimeValue;
    use jiff::{civil::DateTime as CivilDateTime, tz::TimeZone};

    fn local(y: i16, mo: i8, d: i8, h: i8) -> ZonedDateTime {
        CivilDateTime::new(y, mo, d, h, 0, 0, 0)
            .unwrap()
            .to_zoned_datetime(TimeZone::system())
            .unwrap()
    }

    fn tv(time: &str, value: f64) -> TimeValue {
        TimeValue {
            time: time.to_string(),
            value,
        }
    }

    #[test]
    fn outside_temp_peaks_at_14_troughs_at_2_and_stays_in_band() {
        let engine = SeasonalityEngine::new(WeeklySchedule {
            weekday_occupancy: vec![],
            weekend_occupancy: vec![],
        });

        assert!((engine.get_outside_temp(local(2023, 10, 18, 14)) - 35.0).abs() < 0.01);
        assert!((engine.get_outside_temp(local(2023, 10, 18, 2)) - 25.0).abs() < 0.01);
        for hour in 0..24i8 {
            let temp = engine.get_outside_temp(local(2023, 10, 18, hour));
            assert!(
                (25.0..=35.0).contains(&temp),
                "hour={hour}: temp {temp} out of [25, 35]"
            );
        }
    }

    #[test]
    fn occupancy_handles_interpolation_bounds_weekends_and_empty_schedule() {
        let engine = SeasonalityEngine::new(WeeklySchedule {
            weekday_occupancy: vec![tv("06:00", 0.2), tv("12:00", 1.0), tv("18:00", 0.4)],
            weekend_occupancy: vec![tv("08:00", 0.1), tv("16:00", 0.3)],
        });

        // 2023-10-18 is Wednesday: before first, interpolated midpoint, exact point, after last
        assert_eq!(engine.get_occupancy(local(2023, 10, 18, 3)), 0.2);
        assert!((engine.get_occupancy(local(2023, 10, 18, 9)) - 0.6).abs() < 1e-6);
        assert_eq!(engine.get_occupancy(local(2023, 10, 18, 12)), 1.0);
        assert_eq!(engine.get_occupancy(local(2023, 10, 18, 22)), 0.4);

        // 2023-10-21 is Saturday: uses weekend schedule
        assert!((engine.get_occupancy(local(2023, 10, 21, 12)) - 0.2).abs() < 1e-6);

        // Empty schedule returns 0.0, and unparseable times fall back to 00:00
        let empty = SeasonalityEngine::new(WeeklySchedule {
            weekday_occupancy: vec![],
            weekend_occupancy: vec![tv("24:00", 0.5)],
        });
        assert_eq!(empty.get_occupancy(local(2023, 10, 18, 10)), 0.0);
        assert_eq!(empty.get_occupancy(local(2023, 10, 21, 10)), 0.5);
    }
}
