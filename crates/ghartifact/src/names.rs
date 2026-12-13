//! The checks and content types `@actions/artifact` applies to names before it uploads.

use std::path::Path;

use crate::Error;

/// Characters no artifact name or uploaded path may hold, with how the service names them.
const PATH_CHARACTERS: [(char, &str); 9] = [
    ('"', " Double quote \""),
    (':', " Colon :"),
    ('<', " Less than <"),
    ('>', " Greater than >"),
    ('|', " Vertical bar |"),
    ('*', " Asterisk *"),
    ('?', " Question mark ?"),
    ('\r', " Carriage return \\r"),
    ('\n', " Line feed \\n"),
];

/// Characters an artifact name may not hold besides [`PATH_CHARACTERS`].
const NAME_CHARACTERS: [(char, &str); 2] = [('\\', " Backslash \\"), ('/', " Forward slash /")];

/// Fails, in `@actions/artifact`'s words, when `name` is empty or holds a character the service
/// refuses.
pub fn validate_name(name: &str) -> Result<(), Error> {
    if name.is_empty() {
        return Err(Error::Invalid(
            "Provided artifact name input during validation is empty".into(),
        ));
    }
    let all: Vec<(char, &str)> = PATH_CHARACTERS
        .iter()
        .chain(&NAME_CHARACTERS)
        .copied()
        .collect();
    if let Some((_, said)) = all.iter().find(|(c, _)| name.contains(*c)) {
        return Err(Error::Invalid(format!(
            "The artifact name is not valid: {name}. Contains the following character: {said}

Invalid characters include: {}

These characters are not allowed in the artifact name due to limitations with certain file systems such as NTFS. To maintain file system agnostic behavior, these characters are intentionally not allowed to prevent potential problems with downloads on different file systems.",
            listed(&all)
        )));
    }
    Ok(())
}

/// Fails, in `@actions/artifact`'s words, when a path to upload is empty or holds a character
/// the service refuses.
pub fn validate_path(path: &str) -> Result<(), Error> {
    if path.is_empty() {
        return Err(Error::Invalid(
            "Provided file path input during validation is empty".into(),
        ));
    }
    if let Some((_, said)) = PATH_CHARACTERS.iter().find(|(c, _)| path.contains(*c)) {
        return Err(Error::Invalid(format!(
            "The path for one of the files in artifact is not valid: {path}. Contains the following character: {said}

Invalid characters include: {}

The following characters are not allowed in files that are uploaded due to limitations with certain file systems such as NTFS. To maintain file system agnostic behavior, these characters are intentionally not allowed to prevent potential problems with downloads on different file systems.
          ",
            listed(&PATH_CHARACTERS)
        )));
    }
    Ok(())
}

/// The descriptions joined as JavaScript's `Array.toString` joins them.
fn listed(characters: &[(char, &str)]) -> String {
    characters
        .iter()
        .map(|(_, said)| *said)
        .collect::<Vec<_>>()
        .join(",")
}

/// The content type `@actions/artifact` gives an uploaded file by its extension; a zip is
/// `application/zip`.
pub fn mime_type(file_name: &str) -> &'static str {
    let extension = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    match extension.as_str() {
        "txt" => "text/plain",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "csv" => "text/csv",
        "xml" => "text/xml",
        "md" => "text/markdown",
        "js" | "mjs" => "application/javascript",
        "json" => "application/json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        "tiff" | "tif" => "image/tiff",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        "mov" => "video/quicktime",
        "pdf" => "application/pdf",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" => "application/gzip",
        "rar" => "application/vnd.rar",
        "7z" => "application/x-7z-compressed",
        "wasm" => "application/wasm",
        "yaml" | "yml" => "application/x-yaml",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "eot" => "application/vnd.ms-fontobject",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_refused_characters_fail_in_the_stock_words() {
        assert!(validate_name("build-output_1.2").is_ok());
        let error = validate_name("a/b").unwrap_err().to_string();
        assert!(error.starts_with("The artifact name is not valid: a/b. Contains the following character:  Forward slash /"));
        assert!(error.contains("Invalid characters include:  Double quote \", Colon :,"));
        assert!(validate_path("dir/file.txt").is_ok());
        assert!(validate_path("dir/fi:le").is_err());
        assert_eq!(mime_type("my-artifact.zip"), "application/zip");
        assert_eq!(mime_type("REPORT.HTML"), "text/html");
        assert_eq!(mime_type("binary"), "application/octet-stream");
    }
}
