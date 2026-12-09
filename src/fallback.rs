//! The pinentry to hand over to when no Tern window is attached.

use std::{
	ffi::OsString,
	fs,
	os::unix::process::CommandExt,
	path::{Path, PathBuf},
	process::Command,
};

use crate::{conf, setup};

/// Pinentries tried after the one `install` disabled, best first.
const DEFAULTS: [&str; 5] = [
	"pinentry-mac",
	"pinentry",
	"pinentry-curses",
	"pinentry-tty",
	"pinentry-basic",
];

/// The fallback pinentry for `conf_text`, never `own` itself.
pub fn resolve(conf_text: &str, own: Option<&Path>) -> Option<PathBuf> {
	let not_own = |p: &PathBuf| own.is_none_or(|own| p.canonicalize().map_or(true, |c| c != own));
	conf::fallback(conf_text)
		.map(PathBuf::from)
		.filter(|p| setup::is_executable(p))
		.filter(not_own)
		.or_else(|| {
			DEFAULTS
				.iter()
				.filter(|name| cfg!(target_os = "macos") || **name != "pinentry-mac")
				.filter_map(|name| setup::find_program(name))
				.find(not_own)
		})
}

/// Replaces this process with the fallback pinentry, passing `args` on.
/// Returns only when there is none or it can't start.
pub fn exec(args: &[OsString]) -> Option<std::io::Error> {
	let own = std::env::current_exe().and_then(|p| p.canonicalize()).ok();
	let text = fs::read_to_string(setup::homedir().join("gpg-agent.conf")).unwrap_or_default();
	let program = resolve(&text, own.as_deref())?;
	Some(Command::new(program).args(args).exec())
}
