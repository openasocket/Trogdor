use clap::Parser;
#[tokio::main]
async fn main() -> std::process::ExitCode {
    trogdor::cli::run(trogdor::cli::Cli::parse()).await
}
