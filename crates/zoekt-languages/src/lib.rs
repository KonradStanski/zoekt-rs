pub fn detect_language(path: &str, content: &[u8]) -> Option<String> {
    let file_name = std::path::Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(path);

    if let Ok(matches) = linguist::detect_language_by_filename(file_name) {
        if let Some(language) = matches.first() {
            return Some(language.name.to_string());
        }
    }

    if let Some(extension) = std::path::Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
    {
        if let Ok(matches) = linguist::detect_language_by_extension(extension) {
            if let Some(language) = matches.first() {
                return Some(language.name.to_string());
            }
        }
        if let Some(language) = fallback_language_for_extension(extension) {
            return Some(language.to_string());
        }
    }

    if let Ok(matches) = linguist::detect_language_by_extension(path) {
        if let Some(language) = matches.first() {
            return Some(language.name.to_string());
        }
    }

    let text = std::str::from_utf8(content).ok()?;
    match linguist::disambiguate(path, text) {
        Ok(matches) => matches.first().map(|language| language.name.to_string()),
        _ => None,
    }
}

pub fn is_vendored(path: &str) -> bool {
    linguist::is_vendored(path).unwrap_or(false)
}

fn fallback_language_for_extension(extension: &str) -> Option<&'static str> {
    match extension {
        "rs" => Some("Rust"),
        "go" => Some("Go"),
        "py" => Some("Python"),
        "java" => Some("Java"),
        "js" => Some("JavaScript"),
        "ts" => Some("TypeScript"),
        "rb" => Some("Ruby"),
        "cc" | "cpp" | "cxx" | "hpp" | "hxx" => Some("C++"),
        "c" | "h" => Some("C"),
        "kt" => Some("Kotlin"),
        "scala" => Some("Scala"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{detect_language, is_vendored};

    #[test]
    fn detects_language_by_extension() {
        assert_eq!(
            detect_language("src/main.rs", b"fn main() {}"),
            Some("Rust".to_string())
        );
    }

    #[test]
    fn marks_vendor_paths() {
        assert!(is_vendored("node_modules/react/index.js"));
    }
}
