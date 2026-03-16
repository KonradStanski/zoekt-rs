use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use zoekt_git::index_git_worktree;
use zoekt_index::shard_file_name;

#[derive(Debug, Parser)]
struct Args {
    path: PathBuf,
    #[arg(long, default_value = ".")]
    output_dir: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let index = index_git_worktree(&args.path)?;
    let repository_name = index.repository().name.clone();
    std::fs::create_dir_all(&args.output_dir)?;
    let output_path = args.output_dir.join(shard_file_name(&repository_name));
    index.write_to_path(&output_path)?;
    println!("{}", output_path.display());
    Ok(())
}
