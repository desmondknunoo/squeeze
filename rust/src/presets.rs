//! Quality presets, encoder choices and output options.
//!
//! These mirror the Swift app one-for-one so a file compressed with either
//! build looks the same.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Preset {
    HighQuality,
    Balanced,
    Maximum,
    Web,
}

impl Preset {
    pub const ALL: [Preset; 4] = [
        Preset::HighQuality,
        Preset::Balanced,
        Preset::Maximum,
        Preset::Web,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Preset::HighQuality => "High Quality",
            Preset::Balanced => "Balanced",
            Preset::Maximum => "Maximum Compression",
            Preset::Web => "Web Optimized",
        }
    }

    /// Short name on the preset card ("Maximum" rather than the long title).
    pub fn short_name(self) -> &'static str {
        match self {
            Preset::HighQuality => "High Quality",
            Preset::Balanced => "Balanced",
            Preset::Maximum => "Maximum",
            Preset::Web => "Web",
        }
    }

    /// Glyph shown in the preset icon chip (SF Symbols star/scalemass/bolt/globe).
    pub fn icon(self) -> &'static str {
        match self {
            Preset::HighQuality => "★",
            Preset::Balanced => "⚖",
            Preset::Maximum => "⚡",
            Preset::Web => "🌐",
        }
    }

    /// One-line quality note shown under the primary button.
    pub fn footer_note(self) -> &'static str {
        match self {
            Preset::HighQuality => "Best quality. Larger files, ideal for archiving.",
            Preset::Balanced => "Visually lossless for most sharing.",
            Preset::Maximum => "Smallest files. Best for drafts and previews.",
            Preset::Web => "Tuned for fast streaming and social uploads.",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Preset::HighQuality => "Minimal compression. Great for archiving.",
            Preset::Balanced => "Good quality and smaller size. Perfect for everyday use.",
            Preset::Maximum => "Smallest file size. Still looks great for most videos.",
            Preset::Web => "Perfect for sharing online and social media.",
        }
    }

    /// CRF for the software libx264 path.
    pub fn crf(self) -> u32 {
        match self {
            Preset::HighQuality => 20,
            Preset::Balanced => 23,
            Preset::Maximum => 28,
            Preset::Web => 30,
        }
    }

    /// x264 speed preset. Faster than the old build's "slow" everywhere.
    pub fn x264_preset(self) -> &'static str {
        match self {
            Preset::HighQuality => "medium",
            Preset::Balanced => "veryfast",
            Preset::Maximum => "veryfast",
            Preset::Web => "ultrafast",
        }
    }

    /// VideoToolbox `-q:v` quality (0-100, higher = better).
    pub fn videotoolbox_quality(self) -> u32 {
        match self {
            Preset::HighQuality => 75,
            Preset::Balanced => 65,
            Preset::Maximum => 55,
            Preset::Web => 50,
        }
    }

    /// Assumed total output bitrate (Mbps) for size estimates.
    pub fn assumed_bitrate_mbps(self) -> f64 {
        match self {
            Preset::HighQuality => 4.5,
            Preset::Balanced => 3.0,
            Preset::Maximum => 1.0,
            Preset::Web => 1.8,
        }
    }

    /// `-maxrate` ceiling in Mbps before the source-bitrate cap.
    pub fn bitrate_cap_mbps(self) -> f64 {
        match self {
            Preset::HighQuality => 12.0,
            Preset::Balanced => 8.0,
            Preset::Maximum => 4.0,
            Preset::Web => 5.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoder {
    HardwareH264,
    HardwareHEVC,
    SoftwareX264,
}

impl Encoder {
    pub const ALL: [Encoder; 3] = [
        Encoder::HardwareH264,
        Encoder::HardwareHEVC,
        Encoder::SoftwareX264,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Encoder::HardwareH264 => "Hardware H.264",
            Encoder::HardwareHEVC => "Hardware HEVC",
            Encoder::SoftwareX264 => "Software x264",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Encoder::HardwareH264 => "Fastest, plays everywhere",
            Encoder::HardwareHEVC => "Smaller files, fast",
            Encoder::SoftwareX264 => "Best quality, slow",
        }
    }

    /// Short name used by the encoder pills.
    pub fn short_name(self) -> &'static str {
        match self {
            Encoder::HardwareH264 => "H.264",
            Encoder::HardwareHEVC => "HEVC",
            Encoder::SoftwareX264 => "x264",
        }
    }

    pub fn is_hardware(self) -> bool {
        !matches!(self, Encoder::SoftwareX264)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    Original,
    P1080,
    P720,
    P480,
}

impl Resolution {
    pub const ALL: [Resolution; 4] = [
        Resolution::Original,
        Resolution::P1080,
        Resolution::P720,
        Resolution::P480,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Resolution::Original => "Original",
            Resolution::P1080 => "1080p",
            Resolution::P720 => "720p",
            Resolution::P480 => "480p",
        }
    }

    pub fn target_height(self) -> Option<u32> {
        match self {
            Resolution::Original => None,
            Resolution::P1080 => Some(1080),
            Resolution::P720 => Some(720),
            Resolution::P480 => Some(480),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropTemplate {
    Original,
    Wide,
    Portrait,
    Square,
    Classic,
    Tall,
    Custom,
}

impl CropTemplate {
    pub const ALL: [CropTemplate; 7] = [
        CropTemplate::Original,
        CropTemplate::Wide,
        CropTemplate::Portrait,
        CropTemplate::Square,
        CropTemplate::Classic,
        CropTemplate::Tall,
        CropTemplate::Custom,
    ];

    pub fn title(self) -> &'static str {
        match self {
            CropTemplate::Original => "Original",
            CropTemplate::Wide => "16:9",
            CropTemplate::Portrait => "9:16",
            CropTemplate::Square => "1:1",
            CropTemplate::Classic => "4:3",
            CropTemplate::Tall => "4:5",
            CropTemplate::Custom => "Custom…",
        }
    }

    /// Target aspect as width / height; `None` means no constraint.
    pub fn aspect(self) -> Option<f64> {
        match self {
            CropTemplate::Original | CropTemplate::Custom => None,
            CropTemplate::Wide => Some(16.0 / 9.0),
            CropTemplate::Portrait => Some(9.0 / 16.0),
            CropTemplate::Square => Some(1.0),
            CropTemplate::Classic => Some(4.0 / 3.0),
            CropTemplate::Tall => Some(4.0 / 5.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputFormat {
    Mp4,
    Mov,
    Mkv,
}

impl OutputFormat {
    pub const ALL: [OutputFormat; 3] = [OutputFormat::Mp4, OutputFormat::Mov, OutputFormat::Mkv];

    pub fn title(self) -> &'static str {
        match self {
            OutputFormat::Mp4 => "MP4",
            OutputFormat::Mov => "MOV",
            OutputFormat::Mkv => "MKV",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            OutputFormat::Mp4 => "mp4",
            OutputFormat::Mov => "mov",
            OutputFormat::Mkv => "mkv",
        }
    }

    pub fn use_faststart(self) -> bool {
        !matches!(self, OutputFormat::Mkv)
    }
}
