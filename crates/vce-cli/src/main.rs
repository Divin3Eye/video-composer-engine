use anyhow::{bail, Result};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

#[derive(Debug, Parser)]
#[command(name = "vce", version, about = "Video Composer Engine CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Validate and render an edit plan to an MP4.
    Render {
        /// Path to the edit plan JSON.
        plan: PathBuf,
        /// Output MP4 path (not needed with --validate-only).
        #[arg(short = 'o', long = "output")]
        output: Option<PathBuf>,
        /// Only validate the plan; do not render.
        #[arg(long)]
        validate_only: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<()> {
    match cli.command {
        Command::Render {
            plan,
            output,
            validate_only,
        } => {
            if validate_only {
                let plan = vce_engine::load_plan(&plan)?;
                vce_schema::validate_plan(&plan)
                    .map_err(vce_engine::plan::format_validation_errors)?;
                println!("plan is valid: {}", plan_path_display(&plan));
                return Ok(());
            }

            let Some(output) = output else {
                bail!("missing output path; pass -o <out.mp4> (or use --validate-only)");
            };
            let started = Instant::now();
            vce_engine::render_plan(&plan, &output)?;
            let elapsed = started.elapsed().as_secs_f64();
            println!("wrote {}", output.display());
            println!("render time: {:.2}s", elapsed);
            Ok(())
        }
    }
}

fn plan_path_display(plan: &vce_schema::Plan) -> String {
    format!(
        "{} layer(s), {} asset(s), {}x{} @ {} fps",
        plan.layers.len(),
        plan.assets.len(),
        plan.output.width,
        plan.output.height,
        plan.output.fps
    )
}
