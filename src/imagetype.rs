//! Source format detection by magic bytes.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum Type {
    #[default]
    Unknown,
    Jpeg,
    Png,
    WebP,
    Gif,
    Avif,
    Heic,
    Jxl,
    Svg,
    Ico,
    Bmp,
    Tiff,
    Pdf,
    Psd,
    Mp4,
    WebM,
    Mov,
}

use Type::*;

const ALL: [Type; 16] = [
    Jpeg, Png, WebP, Gif, Avif, Heic, Jxl, Svg, Ico, Bmp, Tiff, Pdf, Psd, Mp4, WebM, Mov,
];

impl Type {
    pub fn name(self) -> &'static str {
        match self {
            Unknown => "",
            Jpeg => "jpeg",
            Png => "png",
            WebP => "webp",
            Gif => "gif",
            Avif => "avif",
            Heic => "heic",
            Jxl => "jxl",
            Svg => "svg",
            Ico => "ico",
            Bmp => "bmp",
            Tiff => "tiff",
            Pdf => "pdf",
            Psd => "psd",
            Mp4 => "mp4",
            WebM => "webm",
            Mov => "mov",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Unknown => "application/octet-stream",
            Jpeg => "image/jpeg",
            Png => "image/png",
            WebP => "image/webp",
            Gif => "image/gif",
            Avif => "image/avif",
            Heic => "image/heic",
            Jxl => "image/jxl",
            Svg => "image/svg+xml",
            Ico => "image/x-icon",
            Bmp => "image/bmp",
            Tiff => "image/tiff",
            Pdf => "application/pdf",
            Psd => "image/vnd.adobe.photoshop",
            Mp4 => "video/mp4",
            WebM => "video/webm",
            Mov => "video/quicktime",
        }
    }

    pub fn is_video(self) -> bool {
        matches!(self, Mp4 | WebM | Mov)
    }

    /// Formats rendered at an arbitrary scale on load.
    pub fn is_vector(self) -> bool {
        matches!(self, Svg | Pdf)
    }

    /// Formats Tiamat can produce.
    pub fn can_save(self) -> bool {
        matches!(
            self,
            Jpeg | Png | WebP | Gif | Avif | Jxl | Svg | Mp4 | WebM
        )
    }

    pub fn supports_alpha(self) -> bool {
        matches!(self, Png | WebP | Gif | Avif | Jxl | Svg)
    }

    pub fn supports_animation(self) -> bool {
        matches!(self, Gif | WebP | Mp4 | WebM)
    }

    /// Lossy formats where the q option applies.
    pub fn supports_quality(self) -> bool {
        matches!(self, Jpeg | WebP | Avif | Jxl)
    }

    pub fn parse(s: &str) -> Type {
        let s = s.strip_prefix('.').unwrap_or(s).to_ascii_lowercase();
        match s.as_str() {
            "jpg" | "jpeg" => Jpeg,
            "tif" => Tiff,
            "heif" => Heic,
            _ => ALL.into_iter().find(|t| t.name() == s).unwrap_or(Unknown),
        }
    }

    /// Identifies the type from the first bytes (at least 32 recommended).
    pub fn detect(b: &[u8]) -> Type {
        if b.len() >= 3 && b[0] == 0xFF && b[1] == 0xD8 && b[2] == 0xFF {
            Jpeg
        } else if b.starts_with(b"\x89PNG\r\n\x1a\n") {
            Png
        } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP" {
            WebP
        } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
            Gif
        } else if b.starts_with(&[0xFF, 0x0A])
            || b.starts_with(b"\x00\x00\x00\x0cJXL \x0d\x0a\x87\x0a")
        {
            Jxl
        } else if b.starts_with(&[0, 0, 1, 0]) {
            Ico
        } else if b.starts_with(b"BM") && b.len() >= 14 {
            Bmp
        } else if b.starts_with(b"II*\x00") || b.starts_with(b"MM\x00*") {
            Tiff
        } else if b.starts_with(b"%PDF-") {
            Pdf
        } else if b.starts_with(b"8BPS") {
            Psd
        } else if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
            WebM
        } else if b.len() >= 12 && &b[4..8] == b"ftyp" {
            detect_ftyp(b)
        } else if is_svg(b) {
            Svg
        } else {
            Unknown
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn detect_ftyp(b: &[u8]) -> Type {
    match &b[8..12] {
        b"avif" | b"avis" => Avif,
        b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"mif1" | b"msf1" => {
            // mif1 can be AVIF too; check compatible brands.
            if contains(&b[12..b.len().min(64)], b"avif") {
                Avif
            } else {
                Heic
            }
        }
        b"qt  " => Mov,
        _ => Mp4,
    }
}

fn is_svg(b: &[u8]) -> bool {
    let mut head = &b[..b.len().min(1024)];
    while let [first, rest @ ..] = head {
        if matches!(first, 0xEF | 0xBB | 0xBF | b' ' | b'\t' | b'\r' | b'\n') {
            head = rest;
        } else {
            break;
        }
    }
    head.starts_with(b"<") && contains(&head.to_ascii_lowercase(), b"<svg")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!(
            "{}/testdata/site-local/samples/{name}",
            env!("CARGO_MANIFEST_DIR")
        ))
        .unwrap()
    }

    #[test]
    fn detects_fixtures() {
        for (file, want) in [
            ("example.jpg", Jpeg),
            ("alpha.png", Png),
            ("image.webp", WebP),
            ("earth.gif", Gif),
            ("image.avif", Avif),
            ("image.heic", Heic),
            ("logo.svg", Svg),
            ("grad16.tif", Tiff),
            ("doc.pdf", Pdf),
            ("art.psd", Psd),
            ("video.mp4", Mp4),
            ("video.webm", WebM),
        ] {
            assert_eq!(Type::detect(&fixture(file)), want, "{file}");
        }
    }

    #[test]
    fn parse_names() {
        assert_eq!(Type::parse(".JPG"), Jpeg);
        assert_eq!(Type::parse("tif"), Tiff);
        assert_eq!(Type::parse("heif"), Heic);
        assert_eq!(Type::parse("webm"), WebM);
        assert_eq!(Type::parse("nope"), Unknown);
    }
}
