//! pinentry-tern: a GnuPG pinentry that asks in a native Tern pane.

mod assuan;
mod conf;
mod fallback;
mod ipc;
mod pinentry;
mod secure;
mod setup;
mod tern;
mod ui;

use std::{ffi::OsString, path::PathBuf, process};

use clap::{CommandFactory, Parser, Subcommand, error::ErrorKind};

/// A GnuPG pinentry that asks for passphrases in a native Tern pane.
///
/// Without a command it runs as gpg-agent's pinentry, speaking Assuan on
/// stdin and stdout.
#[derive(Debug, Parser)]
#[command(name = "pinentry-tern", version, args_conflicts_with_subcommands = true)]
struct Cli {
	#[command(subcommand)]
	command: Option<Command>,
	/// Options gpg-agent passes to a pinentry (such as `--display`); handed on to the fallback.
	#[arg(hide = true, trailing_var_arg = true, allow_hyphen_values = true)]
	pinentry_args: Vec<OsString>,
}

#[derive(Debug, Subcommand)]
enum Command {
	/// Point gpg-agent.conf at this binary
	Install {
		/// Don't ask for confirmation
		#[arg(short, long)]
		yes: bool,
	},
	/// Restore the pinentry used before `install`
	Uninstall {
		/// Don't ask for confirmation
		#[arg(short, long)]
		yes: bool,
	},
	/// Show what gpg-agent uses and its cache settings
	Status {
		/// Print JSON
		#[arg(long)]
		json: bool,
	},
	/// Run the dialog in a Tern pane (started by the pinentry itself)
	#[command(hide = true)]
	Ui {
		/// The pinentry's socket
		#[arg(long)]
		socket: PathBuf,
	},
}

fn main() {
	let cli = Cli::parse();
	let code = match cli.command {
		Some(Command::Install { yes }) => setup::install(yes),
		Some(Command::Uninstall { yes }) => setup::uninstall(yes),
		Some(Command::Status { json }) => setup::status(json),
		Some(Command::Ui { socket }) => ui::run(&socket),
		None => {
			// gpg-agent only passes options; a bare word is a mistyped command,
			// which would otherwise sit waiting for Assuan on stdin.
			if let Some(word) = cli
				.pinentry_args
				.first()
				.filter(|a| !a.to_string_lossy().starts_with('-'))
			{
				Cli::command()
					.error(
						ErrorKind::InvalidSubcommand,
						format!("unrecognized command '{}'", word.to_string_lossy()),
					)
					.exit();
			}
			pinentry::run(&cli.pinentry_args)
		}
	};
	process::exit(code);
}

#[cfg(test)]
mod tests {
	use super::*;

	fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
		Cli::try_parse_from(std::iter::once("pinentry-tern").chain(args.iter().copied()))
	}

	#[test]
	fn passes_pinentry_options_through() {
		let cli = parse(&["--display", ":0", "--ttyname", "/dev/pts/1"]).unwrap();
		assert!(cli.command.is_none());
		assert_eq!(cli.pinentry_args, ["--display", ":0", "--ttyname", "/dev/pts/1"]);
		assert!(parse(&[]).unwrap().pinentry_args.is_empty());
	}

	#[test]
	fn parses_commands() {
		assert!(matches!(
			parse(&["install", "-y"]).unwrap().command,
			Some(Command::Install { yes: true })
		));
		assert!(matches!(
			parse(&["uninstall"]).unwrap().command,
			Some(Command::Uninstall { yes: false })
		));
		assert!(matches!(
			parse(&["status", "--json"]).unwrap().command,
			Some(Command::Status { json: true })
		));
		assert!(matches!(
			parse(&["ui", "--socket", "/s"]).unwrap().command,
			Some(Command::Ui { .. })
		));
		assert_eq!(
			parse(&["--version"]).unwrap_err().kind(),
			ErrorKind::DisplayVersion
		);
	}
}
