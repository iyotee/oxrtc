//! Device service messages (F18 OVA3), part four: the clock.
//! `GetSystemDateAndTime` answers the [`SystemDateTime`] the clock module
//! reads (OVA2, so a client's offset and a device's answer share one type);
//! `SetSystemDateAndTime` carries the UTC time to set.

use crate::clock::{DateTime, SystemDateTime};
use crate::op::{Operation, body, expect_request, expect_response, unit_request};
use crate::tree::Node;
use crate::value::{Error, bool_text};
use crate::writer::{Writer, ns};

fn write_date_time(w: &mut Writer, wrapper: &str, d: &DateTime) {
    w.open("tt", wrapper, &[]);
    w.open("tt", "Time", &[]);
    w.element("tt", "Hour", &[], &d.hour.to_string());
    w.element("tt", "Minute", &[], &d.minute.to_string());
    w.element("tt", "Second", &[], &d.second.to_string());
    w.close("tt", "Time");
    w.open("tt", "Date", &[]);
    w.element("tt", "Year", &[], &d.year.to_string());
    w.element("tt", "Month", &[], &d.month.to_string());
    w.element("tt", "Day", &[], &d.day.to_string());
    w.close("tt", "Date");
    w.close("tt", wrapper);
}

fn write_clock(w: &mut Writer, t: &SystemDateTime) {
    w.element("tt", "DateTimeType", &[], t.date_time_type.as_deref().unwrap_or("Manual"));
    w.element("tt", "DaylightSavings", &[], bool_text(t.daylight_savings));
    if let Some(tz) = &t.tz {
        w.open("tt", "TimeZone", &[]);
        w.element("tt", "TZ", &[], tz);
        w.close("tt", "TimeZone");
    }
    if let Some(d) = &t.utc {
        write_date_time(w, "UTCDateTime", d);
    }
    if let Some(d) = &t.local {
        write_date_time(w, "LocalDateTime", d);
    }
}

/// `GetSystemDateAndTime`: the answer is the [`SystemDateTime`] the clock
/// module reads.
pub struct GetSystemDateAndTime;

impl Operation for GetSystemDateAndTime {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "GetSystemDateAndTime";
    type Request = ();
    type Response = SystemDateTime;
    unit_request!();

    fn build_response(r: &SystemDateTime) -> String {
        body(Self::NS, "GetSystemDateAndTimeResponse", |w, p| {
            w.open(p, "SystemDateAndTime", &[]);
            write_clock(w, r);
            w.close(p, "SystemDateAndTime");
        })
    }

    fn parse_response(b: &Node) -> Result<SystemDateTime, Error> {
        expect_response::<Self>(b)?;
        Ok(SystemDateTime::from_body(b))
    }
}

/// `SetSystemDateAndTime`: the request is the time to set.
pub struct SetSystemDateAndTime;

impl Operation for SetSystemDateAndTime {
    const NS: &'static str = ns::TDS;
    const NAME: &'static str = "SetSystemDateAndTime";
    type Request = SystemDateTime;
    type Response = ();

    fn build_request(r: &SystemDateTime) -> String {
        body(Self::NS, Self::NAME, |w, _| write_clock_request(w, r))
    }

    fn parse_request(b: &Node) -> Result<SystemDateTime, Error> {
        expect_request::<Self>(b)?;
        Ok(SystemDateTime::from_body(b))
    }

    fn build_response(_: &()) -> String {
        body(Self::NS, "SetSystemDateAndTimeResponse", |_, _| {})
    }

    fn parse_response(b: &Node) -> Result<(), Error> {
        expect_response::<Self>(b)
    }
}

fn write_clock_request(w: &mut Writer, t: &SystemDateTime) {
    w.element("tds", "DateTimeType", &[], t.date_time_type.as_deref().unwrap_or("Manual"));
    w.element("tds", "DaylightSavings", &[], bool_text(t.daylight_savings));
    if let Some(tz) = &t.tz {
        w.open("tds", "TimeZone", &[]);
        w.element("tt", "TZ", &[], tz);
        w.close("tds", "TimeZone");
    }
    if let Some(d) = &t.utc {
        let mut inner = Writer::new();
        write_date_time(&mut inner, "UTCDateTime", d);
        w.raw(&inner.finish().replace("tt:UTCDateTime", "tds:UTCDateTime"));
    }
}
