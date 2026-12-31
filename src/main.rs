use std::process::ExitCode;

fn main() -> ExitCode {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let launch = match mobi::cli::parse_and_validate() {
        Ok(cfg) => cfg,
        Err(err) => {
            eprintln!("mobi: {err}");
            return ExitCode::FAILURE;
        }
    };

    if !launch.foreground && !launch.detached {
        if let Err(err) = mobi::detach::spawn_detached_and_wait(&launch) {
            eprintln!("mobi: {err}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    if let Err(err) = mobi::app::run(launch) {
        eprintln!("mobi: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}
