//! Small text formatters shared by the UI.

pub fn file_size(bytes: u64) -> String {
    let bytes = bytes as f64;
    if bytes >= 1_000_000_000.0 {
        format!("{:.2} GB", bytes / 1_000_000_000.0)
    } else if bytes >= 1_000_000.0 {
        format!("{:.0} MB", bytes / 1_000_000.0)
    } else if bytes >= 1_000.0 {
        format!("{:.0} KB", bytes / 1_000.0)
    } else {
        format!("{bytes:.0} B")
    }
}

/// "About 1.2 GB" / "About 68 MB" — display-only estimate.
pub fn estimate(bytes: u64) -> String {
    if bytes == 0 {
        return String::new();
    }
    let mb = bytes as f64 / 1_000_000.0;
    if mb >= 1000.0 {
        format!("About {:.1} GB", mb / 1000.0)
    } else {
        format!("About {:.0} MB", mb)
    }
}

pub fn duration(seconds: f64) -> String {
    if seconds <= 0.0 {
        return "--:--".into();
    }
    let total = seconds as u64;
    let (hours, minutes, secs) = (total / 3600, (total % 3600) / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{secs:02}")
    } else {
        format!("{minutes}:{secs:02}")
    }
}

pub fn eta(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return String::new();
    }
    if seconds < 1.0 {
        return "Almost done".into();
    }
    if seconds < 60.0 {
        return format!("About {:.0} sec left", seconds);
    }
    format!("About {:.0} min left", seconds / 60.0)
}

pub fn elapsed(seconds: f64) -> String {
    let total = seconds as u64;
    let (minutes, secs) = (total / 60, total % 60);
    if minutes > 0 {
        format!("{minutes}m {secs:02}s")
    } else {
        format!("{seconds:.1}s")
    }
}

/// Percentage of the original that was saved.
pub fn savings_percent(input: u64, output: u64) -> f64 {
    if input == 0 {
        return 0.0;
    }
    (1.0 - output as f64 / input as f64) * 100.0
}
