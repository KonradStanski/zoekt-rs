use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use clap::Parser;
use zoekt_demo_cli::{index_path_for_demo, router};

#[derive(Debug, Parser)]
struct Args {
    #[arg(long, default_value = ".")]
    path: PathBuf,
    #[arg(long, default_value = "127.0.0.1:6080")]
    listen: String,
    #[arg(long)]
    output_dir: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args::parse();
    let indexed = index_path_for_demo(&args.path, args.output_dir)?;
    let searcher = Arc::new(indexed.open_searcher()?);
    let app = router(searcher);

    println!(
        "indexed {} into {}",
        indexed.repository_name,
        indexed.shard_path.display()
    );
    println!("serving demo UI and API at http://{}", args.listen);

    let listener = tokio::net::TcpListener::bind(&args.listen).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
