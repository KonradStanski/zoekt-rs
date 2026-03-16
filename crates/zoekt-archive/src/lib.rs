use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow};
use flate2::read::GzDecoder;
use tar::Archive;
use zip::ZipArchive;
use zoekt_core::Repository;
use zoekt_index::{Document, InMemoryIndex};

pub fn index_archive(archive_path: &Path) -> Result<InMemoryIndex> {
    let repository_name = repository_name(archive_path);
    let repository = Repository {
        name: repository_name,
        ..Repository::default()
    };

    let documents = if is_zip(archive_path) {
        read_zip(archive_path)?
    } else if is_tar(archive_path) {
        read_tar(archive_path)?
    } else {
        return Err(anyhow!(
            "unsupported archive format for {}",
            archive_path.display()
        ));
    };

    Ok(InMemoryIndex::build(repository, documents))
}

fn read_zip(path: &Path) -> Result<Vec<Document>> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file)?;
    let mut documents = Vec::new();

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if !entry.is_file() {
            continue;
        }

        let Some(path) = entry.enclosed_name().map(PathBuf::from) else {
            continue;
        };

        let mut content = Vec::new();
        entry.read_to_end(&mut content)?;
        documents.push(Document::new(normalize_path(&path), content));
    }

    Ok(documents)
}

fn read_tar(path: &Path) -> Result<Vec<Document>> {
    let bytes = std::fs::read(path)?;
    let reader: Box<dyn Read> = if path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("gz") || ext.eq_ignore_ascii_case("tgz"))
        .unwrap_or(false)
    {
        Box::new(GzDecoder::new(Cursor::new(bytes)))
    } else {
        Box::new(Cursor::new(bytes))
    };

    let mut archive = Archive::new(reader);
    let mut documents = Vec::new();
    for entry in archive.entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }

        let path = entry.path()?.into_owned();
        let mut content = Vec::new();
        entry.read_to_end(&mut content)?;
        documents.push(Document::new(normalize_path(&path), content));
    }

    Ok(documents)
}

fn normalize_path(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

fn repository_name(path: &Path) -> String {
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "archive".to_string());
    for suffix in [".tar.gz", ".tgz", ".tar", ".zip"] {
        if let Some(stripped) = file_name.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    file_name
}

fn is_zip(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("zip"))
        .unwrap_or(false)
}

fn is_tar(path: &Path) -> bool {
    let name = path.to_string_lossy();
    name.ends_with(".tar") || name.ends_with(".tar.gz") || name.ends_with(".tgz")
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::{Cursor, Write};

    use flate2::{Compression, write::GzEncoder};
    use tar::Builder;
    use tempfile::tempdir;
    use zip::write::SimpleFileOptions;

    use zoekt_core::SearchOptions;
    use zoekt_query::parse;

    use crate::index_archive;

    #[test]
    fn indexes_zip_archives_and_searches_contents() {
        let tempdir = tempdir().unwrap();
        let archive_path = tempdir.path().join("sample.zip");
        let file = File::create(&archive_path).unwrap();
        let mut archive = zip::ZipWriter::new(file);

        archive
            .start_file("src/lib.rs", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"pub fn alpha() {}").unwrap();
        archive
            .start_file("README.md", SimpleFileOptions::default())
            .unwrap();
        archive.write_all(b"zip search fixture").unwrap();
        archive.finish().unwrap();

        let index = index_archive(&archive_path).unwrap();
        let result = index
            .search(&parse("alpha").unwrap(), &SearchOptions::default())
            .unwrap();

        assert_eq!(index.repository().name, "sample");
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].file_name, "src/lib.rs");
    }

    #[test]
    fn indexes_tar_gz_archives_and_searches_contents() {
        let tempdir = tempdir().unwrap();
        let archive_path = tempdir.path().join("sample.tar.gz");
        let tar_gz = File::create(&archive_path).unwrap();
        let encoder = GzEncoder::new(tar_gz, Compression::default());
        let mut archive = Builder::new(encoder);

        let bytes = b"pub fn beta() {}";
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        archive
            .append_data(&mut header, "src/main.rs", Cursor::new(bytes))
            .unwrap();
        archive.finish().unwrap();
        let encoder = archive.into_inner().unwrap();
        encoder.finish().unwrap();

        let index = index_archive(&archive_path).unwrap();
        let result = index
            .search(&parse("beta").unwrap(), &SearchOptions::default())
            .unwrap();

        assert_eq!(index.repository().name, "sample");
        assert_eq!(result.files.len(), 1);
        assert_eq!(result.files[0].file_name, "src/main.rs");
    }
}
