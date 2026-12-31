//! Prints the next task and the review state of one GitHub pull request.

mod billing;
mod gh;
mod has_ci;
mod pr_ref;
mod rules;
mod scripts;
mod state;
mod text;

use std::env;
use std::process::ExitCode;

const USAGE: &str = "usage: pr-next-task-getter <pr-url | owner/repo#N>";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let [arg] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let Some(pr) = pr_ref::parse(arg) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    match state::run(&pr, arg) {
        Ok(line) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("pr-next-task-getter: {e}");
            ExitCode::from(1)
        }
    }
}
