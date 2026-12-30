//! GPUI user interface.
//!
//! Everything in this module runs on the GPUI main thread. Pages and widgets
//! read state through `AppCore` / `PlayerHub` and act on playback only through
//! `Player`'s public methods.

pub mod account_dialogs;
pub mod assets;
pub mod color_utils;
pub mod components;
pub mod cover;
pub mod cover_effects;
pub mod lyrics_view;
pub mod now_playing;
pub mod pages;
pub mod player_bar;
pub mod playlist_dialogs;
pub mod preferences;
pub mod queue_panel;
pub mod root;
pub mod stream_info;
pub mod theme;

/// "m:ss" for timings, "h:mm:ss" from an hour up.
pub fn format_time(seconds: f64) -> String {
    if seconds.is_nan() || seconds <= 0.0 {
        return "0:00".to_owned();
    }
    let total = seconds as u64;
    if total >= 3600 {
        return format!("{}:{:02}:{:02}", total / 3600, (total % 3600) / 60, total % 60);
    }
    format!("{}:{:02}", total / 60, total % 60)
}

/// Human duration for a total in seconds: "1 hr 2 min", "58 min", "1 min".
pub fn format_total_duration(seconds: u32) -> String {
    if seconds < 60 {
        let n = seconds;
        return format!("{n} second{}", if n == 1 { "" } else { "s" });
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" });
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if rest == 0 {
        format!("{hours} hour{}", if hours == 1 { "" } else { "s" })
    } else {
        format!("{hours} hr {rest} min")
    }
}

/// Compact human count for subscribers/views ("1.5M", "23K").
pub fn format_count(value: u64) -> String {
    if value >= 1_000_000_000 {
        format!("{:.1}B", value as f64 / 1_000_000_000.0)
    } else if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / 1_000_000.0)
    } else if value >= 1_000 {
        format!("{:.1}K", value as f64 / 1_000.0)
    } else {
        value.to_string()
    }
}

/// Short label for a track list or queue: "3:45".
pub fn format_track_time(seconds: Option<u32>) -> String {
    seconds.map(|s| format_time(f64::from(s))).unwrap_or_default()
}

// Compiled once. These ran on every cover load, on the UI thread, and building
// a regex costs about a millisecond.
static SIGNATURE_PARAMS: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"([?&])(sqp|rs)=[^&]*&?").expect("static regex"));
static WIDTH_HEIGHT: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"([=-])w\d+-h\d+").expect("static regex"));
static SQUARE_SIZE: std::sync::LazyLock<regex::Regex> =
    std::sync::LazyLock::new(|| regex::Regex::new(r"([=-])s\d+(-|$)").expect("static regex"));

/// Port of ui.utils.get_high_res_url: ask YouTube's image hosts for a sharper size.
pub fn high_res_url(url: &str, target_size: Option<u32>) -> String {
    if url.is_empty() {
        return String::new();
    }
    let clean = if url.contains("vi_locker") || url.contains("/pl_c/") {
        url.to_owned()
    } else {
        SIGNATURE_PARAMS.replace_all(url, "$1").replace("?&", "?").trim_end_matches(['?', '&']).to_owned()
    };
    if clean.contains("i.ytimg.com") {
        for quality in ["maxresdefault", "sddefault", "hqdefault", "mqdefault", "default"] {
            if clean.contains(quality) {
                return clean.replace(quality, "maxresdefault");
            }
        }
        return clean;
    }
    let dim = target_size.map(|s| s * 2).unwrap_or(544);
    if clean.contains("googleusercontent.com") || clean.contains("ggpht.com") {
        if WIDTH_HEIGHT.is_match(&clean) {
            return WIDTH_HEIGHT.replace_all(&clean, format!("${{1}}w{dim}-h{dim}")).into_owned();
        }
        return SQUARE_SIZE.replace_all(&clean, format!("${{1}}s{dim}$2")).into_owned();
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_res_url_rewrites_known_hosts() {
        assert_eq!(high_res_url("https://lh3.googleusercontent.com/abc=w120-h120-l90-rj", Some(56)), "https://lh3.googleusercontent.com/abc=w112-h112-l90-rj");
        assert_eq!(high_res_url("https://lh3.googleusercontent.com/abc=s88", None), "https://lh3.googleusercontent.com/abc=s544");
        assert_eq!(high_res_url("https://i.ytimg.com/vi/x/hqdefault.jpg?sqp=a&rs=b", Some(56)), "https://i.ytimg.com/vi/x/maxresdefault.jpg?rs=b");
        let signed = "https://i.ytimg.com/pl_c/PL1/studio_square_thumbnail.jpg?sqp=a&rs=b";
        assert_eq!(high_res_url(signed, Some(150)), signed);
        assert_eq!(high_res_url("", None), "");
    }

    #[test]
    fn times_are_formatted_like_the_gtk_app() {
        assert_eq!(format_time(0.0), "0:00");
        assert_eq!(format_time(65.4), "1:05");
        assert_eq!(format_time(3661.0), "1:01:01");
        assert_eq!(format_total_duration(90), "1 minute");
        assert_eq!(format_total_duration(3700), "1 hr 1 min");
    }
}
