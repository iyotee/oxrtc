//! What a slate says: the operator's text for the cause, or the built-in one,
//! through the template expansion.

use std::time::SystemTime;

use oxrtc_core::{GapCause, GapConfig};

use crate::template::{Values, expand};

/// The text a slate has for `cause` when the operator did not give one. The
/// `offline` text is the one the configuration documents.
pub fn default_text(cause: GapCause) -> &'static str {
    match cause {
        GapCause::Connecting => "%name\nCONNECTING",
        GapCause::Away => "STREAM IS OFFLINE",
        GapCause::Refused => "%name\nACCESS REFUSED",
        GapCause::Failed => "%name\nSTREAM UNAVAILABLE",
        GapCause::Forced => "%name\nMAINTENANCE",
    }
}

/// The word `%cause` stands for.
fn cause_word(cause: GapCause) -> &'static str {
    match cause {
        GapCause::Forced => "maintenance",
        other => other.name(),
    }
}

/// The line `clock: true` adds under a text that does not ask for the elapsed time itself.
const CLOCK_LINE: &str = "%elapsed";

/// The slate's text for `cause` now: the configured text or the built-in one,
/// expanded (at most 256 bytes, printable, see [`crate::template`]). With
/// `clock` on, a text that has no `%elapsed` of its own gets a last line with
/// the time the source has been away.
pub fn slate_text(
    config: &GapConfig,
    name: &str,
    cause: GapCause,
    since: SystemTime,
    now: SystemTime,
    utc_offset_minutes: i32,
) -> String {
    let template = config.text.of(cause).unwrap_or_else(|| default_text(cause));
    let with_clock;
    let template = if config.clock && !template.contains("%elapsed") {
        with_clock = format!("{template}\n{CLOCK_LINE}");
        with_clock.as_str()
    } else {
        template
    };
    expand(template, &Values { name, cause: cause_word(cause), since, now, utc_offset_minutes })
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, UNIX_EPOCH};

    use super::*;

    #[test]
    fn every_cause_has_a_text_and_the_operators_wins() {
        let mut config = GapConfig::default();
        let at = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        for cause in GapCause::ALL {
            assert!(!slate_text(&config, "porch", cause, at, at, 0).is_empty());
        }
        config.clock = false;
        assert_eq!(slate_text(&config, "porch", GapCause::Away, at, at, 0), "STREAM IS OFFLINE");
        assert_eq!(slate_text(&config, "porch", GapCause::Forced, at, at, 0), "porch\nMAINTENANCE");
        config.text.away = Some("%name is %cause".to_owned());
        assert_eq!(slate_text(&config, "porch", GapCause::Away, at, at, 0), "porch is away");
    }

    #[test]
    fn the_clock_is_a_last_line_unless_the_text_has_its_own_elapsed_time() {
        let mut config = GapConfig::default();
        let since = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let now = since + Duration::from_secs(185);
        assert_eq!(slate_text(&config, "porch", GapCause::Away, since, now, 0), "STREAM IS OFFLINE\n3 min 05 s");
        assert_eq!(
            slate_text(&config, "porch", GapCause::Failed, since, now, 0),
            "porch\nSTREAM UNAVAILABLE\n3 min 05 s"
        );
        config.text.away = Some("gone for %elapsed".to_owned());
        assert_eq!(slate_text(&config, "porch", GapCause::Away, since, now, 0), "gone for 3 min 05 s");
        config.clock = false;
        config.text.away = Some("gone".to_owned());
        assert_eq!(slate_text(&config, "porch", GapCause::Away, since, now, 0), "gone");
    }
}
