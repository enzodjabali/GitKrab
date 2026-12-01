use image::ImageFormat;

const SVG_EXTENSION: &str = "svg";
const PDF_EXTENSION: &str = "pdf";
const SVG_SNIFF_LENGTH: usize = 4096;
const SVG_ROOT: &str = "<svg";
const PREVIEWED_IMAGES: [ImageFormat; 7] = [
    ImageFormat::Png,
    ImageFormat::Jpeg,
    ImageFormat::Gif,
    ImageFormat::WebP,
    ImageFormat::Bmp,
    ImageFormat::Ico,
    ImageFormat::Tiff,
];
const SIGNATURES: [(&[u8], &str); 14] = [
    (b"PK\x03\x04", "ZIP archive"),
    (b"PK\x05\x06", "ZIP archive"),
    (b"\x1f\x8b", "Gzip archive"),
    (b"7z\xbc\xaf\x27\x1c", "7-Zip archive"),
    (b"Rar!\x1a\x07", "RAR archive"),
    (b"\xfd7zXZ\x00", "XZ archive"),
    (b"BZh", "Bzip2 archive"),
    (b"\x28\xb5\x2f\xfd", "Zstandard archive"),
    (b"\x7fELF", "ELF executable"),
    (b"MZ", "Windows executable"),
    (b"\x00asm", "WebAssembly module"),
    (b"SQLite format 3\x00", "SQLite database"),
    (b"OggS", "Ogg media"),
    (b"wOFF", "WOFF font"),
];
const EXTENSIONS: [(&str, &str); 40] = [
    ("7z", "7-Zip archive"),
    ("apk", "Android package"),
    ("avif", "AVIF image"),
    ("bz2", "Bzip2 archive"),
    ("db", "Database"),
    ("deb", "Debian package"),
    ("dll", "Windows library"),
    ("dmg", "Disk image"),
    ("docx", "Word document"),
    ("exe", "Windows executable"),
    ("flac", "FLAC audio"),
    ("gz", "Gzip archive"),
    ("heic", "HEIC image"),
    ("img", "Disk image"),
    ("iso", "Disk image"),
    ("jar", "Java archive"),
    ("mkv", "Matroska video"),
    ("mov", "QuickTime video"),
    ("mp3", "MP3 audio"),
    ("mp4", "MP4 video"),
    ("odt", "OpenDocument text"),
    ("ods", "OpenDocument spreadsheet"),
    ("otf", "OpenType font"),
    ("pptx", "PowerPoint presentation"),
    ("psd", "Photoshop image"),
    ("rar", "RAR archive"),
    ("so", "Shared library"),
    ("sqlite", "SQLite database"),
    ("tar", "Tar archive"),
    ("tgz", "Gzip archive"),
    ("ttf", "TrueType font"),
    ("wasm", "WebAssembly module"),
    ("wav", "WAV audio"),
    ("webm", "WebM video"),
    ("woff", "WOFF font"),
    ("woff2", "WOFF2 font"),
    ("xlsx", "Excel spreadsheet"),
    ("xz", "XZ archive"),
    ("zip", "ZIP archive"),
    ("zst", "Zstandard archive"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Image(ImageFormat),
    Svg,
    Pdf,
    Other,
}

impl FileKind {
    pub fn of(path: &str, content: &[u8]) -> Self {
        if let Ok(format) = image::guess_format(content)
            && PREVIEWED_IMAGES.contains(&format)
        {
            return FileKind::Image(format);
        }
        if is_pdf(content) {
            return FileKind::Pdf;
        }
        if extension(path).as_deref() == Some(SVG_EXTENSION) && looks_like_svg(content) {
            return FileKind::Svg;
        }
        FileKind::Other
    }

    pub fn from_path(path: &str) -> Self {
        match extension(path).as_deref() {
            Some(SVG_EXTENSION) => FileKind::Svg,
            Some(PDF_EXTENSION) => FileKind::Pdf,
            Some(extension) => ImageFormat::from_extension(extension)
                .filter(|format| PREVIEWED_IMAGES.contains(format))
                .map_or(FileKind::Other, FileKind::Image),
            None => FileKind::Other,
        }
    }

    pub fn description(self, path: &str, content: &[u8]) -> String {
        match self {
            FileKind::Image(format) => format!("{} image", image_name(format)),
            FileKind::Svg => "SVG image".to_string(),
            FileKind::Pdf => "PDF document".to_string(),
            FileKind::Other => describe_other(path, content),
        }
    }
}

pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return match bytes {
            1 => "1 byte".to_string(),
            _ => format!("{bytes} bytes"),
        };
    }
    let mut value = bytes as f64 / 1024.;
    let mut unit = 0;
    while value >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    if value < 10. {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

fn is_pdf(content: &[u8]) -> bool {
    const PDF_SIGNATURE: &[u8] = b"%PDF-";
    const PDF_SIGNATURE_WINDOW: usize = 1024;
    content[..content.len().min(PDF_SIGNATURE_WINDOW)]
        .windows(PDF_SIGNATURE.len())
        .any(|window| window == PDF_SIGNATURE)
}

fn looks_like_svg(content: &[u8]) -> bool {
    let start = &content[..content.len().min(SVG_SNIFF_LENGTH)];
    !start.contains(&0) && String::from_utf8_lossy(start).contains(SVG_ROOT)
}

fn extension(path: &str) -> Option<String> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let (stem, extension) = name.rsplit_once('.')?;
    (!stem.is_empty() && !extension.is_empty()).then(|| extension.to_ascii_lowercase())
}

fn image_name(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "PNG",
        ImageFormat::Jpeg => "JPEG",
        ImageFormat::Gif => "GIF",
        ImageFormat::WebP => "WebP",
        ImageFormat::Bmp => "BMP",
        ImageFormat::Ico => "ICO",
        ImageFormat::Tiff => "TIFF",
        _ => "Unknown",
    }
}

fn describe_other(path: &str, content: &[u8]) -> String {
    let guessed = FileKind::from_path(path);
    if guessed != FileKind::Other {
        return guessed.description(path, content);
    }
    let extension = extension(path);
    if let Some(extension) = &extension
        && let Some((_, name)) = EXTENSIONS
            .iter()
            .find(|(known, _)| *known == extension.as_str())
    {
        return name.to_string();
    }
    if let Some((_, name)) = SIGNATURES
        .iter()
        .find(|(signature, _)| content.starts_with(signature))
    {
        return name.to_string();
    }
    match extension {
        Some(extension) => format!("{} file", extension.to_ascii_uppercase()),
        None => "Binary file".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0dIHDR";
    const JPEG: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF";
    const GIF: &[u8] = b"GIF89a\x01\x00\x01\x00";
    const WEBP: &[u8] = b"RIFF\x24\x00\x00\x00WEBPVP8 ";
    const BMP: &[u8] = b"BM\x3e\x00\x00\x00\x00\x00";
    const ICO: &[u8] = b"\x00\x00\x01\x00\x01\x00\x10\x10";
    const TIFF: &[u8] = b"II*\x00\x08\x00\x00\x00";

    #[test]
    fn recognizes_images_by_their_content() {
        let cases = [
            (PNG, ImageFormat::Png),
            (JPEG, ImageFormat::Jpeg),
            (GIF, ImageFormat::Gif),
            (WEBP, ImageFormat::WebP),
            (BMP, ImageFormat::Bmp),
            (ICO, ImageFormat::Ico),
            (TIFF, ImageFormat::Tiff),
        ];
        for (content, format) in cases {
            assert_eq!(
                FileKind::of("renamed.bin", content),
                FileKind::Image(format)
            );
        }
        assert_eq!(
            FileKind::of("logo.png", PNG).description("logo.png", PNG),
            "PNG image"
        );
        assert_eq!(
            FileKind::of("photo.jpg", JPEG).description("photo.jpg", JPEG),
            "JPEG image"
        );
    }

    #[test]
    fn does_not_trust_an_image_extension_without_the_content() {
        let pointer = b"version https://git-lfs.github.com/spec/v1\noid sha256:0\n";

        assert_eq!(FileKind::of("logo.png", pointer), FileKind::Other);
        assert_eq!(FileKind::of("logo.png", b""), FileKind::Other);
    }

    #[test]
    fn recognizes_pdf_documents_even_after_leading_bytes() {
        assert_eq!(FileKind::of("manual.pdf", b"%PDF-1.7\n"), FileKind::Pdf);
        assert_eq!(FileKind::of("scan", b"\r\n\r\n%PDF-1.4\n"), FileKind::Pdf);
        assert_eq!(FileKind::of("manual.pdf", b"not a pdf"), FileKind::Other);
        assert_eq!(
            FileKind::Pdf.description("manual.pdf", b"%PDF-1.7"),
            "PDF document"
        );
    }

    #[test]
    fn recognizes_svg_drawings_by_extension_and_root_element() {
        let drawing = br#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>"#;

        assert_eq!(FileKind::of("icons/Badge.SVG", drawing), FileKind::Svg);
        assert_eq!(FileKind::of("drawing.xml", drawing), FileKind::Other);
        assert_eq!(
            FileKind::of("broken.svg", b"<html></html>"),
            FileKind::Other
        );
        assert_eq!(FileKind::from_path("icons/badge.svg"), FileKind::Svg);
        assert_eq!(FileKind::from_path("icons/svg"), FileKind::Other);
        assert_eq!(FileKind::from_path(".svg"), FileKind::Other);
        assert_eq!(FileKind::from_path("docs/Manual.PDF"), FileKind::Pdf);
        assert_eq!(
            FileKind::from_path("photo.jpeg"),
            FileKind::Image(ImageFormat::Jpeg)
        );
        assert_eq!(FileKind::from_path("archive.zip"), FileKind::Other);
    }

    #[test]
    fn describes_other_binary_files_by_extension_then_content() {
        let describe =
            |path: &str, content: &[u8]| FileKind::of(path, content).description(path, content);

        assert_eq!(describe("dist/package.zip", b"PK\x03\x04"), "ZIP archive");
        assert_eq!(
            describe("dist/bundle.tar.gz", b"\x1f\x8b\x08"),
            "Gzip archive"
        );
        assert_eq!(describe("report.docx", b"PK\x03\x04"), "Word document");
        assert_eq!(describe("bin/tool", b"\x7fELF\x02"), "ELF executable");
        assert_eq!(describe("data/blob", b"\x00\x01\x02"), "Binary file");
        assert_eq!(describe("firmware.bin", b"\x00\x01"), "BIN file");
        assert_eq!(describe("huge.png", b""), "PNG image");
        assert_eq!(describe("huge.pdf", b""), "PDF document");
    }

    #[test]
    fn formats_file_sizes_for_people() {
        assert_eq!(format_size(0), "0 bytes");
        assert_eq!(format_size(1), "1 byte");
        assert_eq!(format_size(1023), "1023 bytes");
        assert_eq!(format_size(1024), "1.0 KB");
        assert_eq!(format_size(18_700), "18 KB");
        assert_eq!(format_size(5 * 1024 * 1024 + 512 * 1024), "5.5 MB");
        assert_eq!(format_size(70_000_000), "67 MB");
        assert_eq!(format_size(3 * 1024 * 1024 * 1024), "3.0 GB");
    }
}
