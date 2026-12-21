use clap::Parser;
use mise::cli::Cli;
use mise::output::Sink;

fn main() -> color_eyre::eyre::Result<()> {
    color_eyre::install()?;
    mise::logging::init(Sink::detect());

    let cli = Cli::parse();
    cli.run()
}
