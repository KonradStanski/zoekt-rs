use std::path::PathBuf;

use anyhow::Result;
use clap::Parser;
use zoekt_index::{index_directory, shard_file_name};

#[derive(Debug, Parser)]
struct Args {
    path: PathBuf,
    #[arg(long, default_value = ".")]
    output_dir: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let repository_name = args
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| args.path.to_string_lossy().into_owned());
    let index = index_directory(&repository_name, &args.path)?;
    std::fs::create_dir_all(&args.output_dir)?;
    let output_path = args.output_dir.join(shard_file_name(&repository_name));
    index.write_to_path(&output_path)?;
    println!("{}", output_path.display());
    Ok(())
}
