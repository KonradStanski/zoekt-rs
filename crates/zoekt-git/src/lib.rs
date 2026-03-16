use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use zoekt_core::{Repository, RepositoryBranch};
use zoekt_index::{Document, InMemoryIndex};

pub fn index_git_worktree(repository_path: &Path) -> Result<InMemoryIndex> {
    let repo = gix::discover(repository_path).with_context(|| {
        format!(
            "failed to discover git repository at {}",
            repository_path.display()
        )
    })?;
    let workdir = repo
        .workdir()
        .map(PathBuf::from)
        .unwrap_or_else(|| repository_path.to_path_buf());

    let head_name = repo
        .head_name()
        .ok()
        .flatten()
        .map(|name| name.as_bstr().to_string())
        .unwrap_or_else(|| "HEAD".to_string());

    let remote_url = repo
        .config_snapshot()
        .string("remote.origin.url")
        .map(|value| value.to_string());

    let repository = Repository {
        name: repository_name(&workdir),
        url: remote_url,
        branches: vec![RepositoryBranch {
            name: head_name,
            version: String::new(),
        }],
        ..Repository::default()
    };

    let mut builder = ignore::WalkBuilder::new(&workdir);
    builder.hidden(false).git_ignore(true).git_exclude(true);
    let mut documents = Vec::new();
    for entry in builder.build().filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if path
            .components()
            .any(|component| component.as_os_str() == ".git")
        {
            continue;
        }
        let relative = path.strip_prefix(&workdir).unwrap_or(path);
        let content = std::fs::read(path)?;
        let mut document = Document::new(relative.to_string_lossy(), content);
        document.branches.push(repository.branches[0].name.clone());
        documents.push(document);
    }

    Ok(InMemoryIndex::build(repository, documents))
}

fn repository_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "repository".to_string())
}
