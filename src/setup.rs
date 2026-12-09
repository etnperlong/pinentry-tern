//! `install`, `uninstall` and `status`: pointing gpg-agent at this binary.

use std::{
	env, fs,
	io::{self, BufRead, Write},
	os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
	path::{Path, PathBuf},
	process::Command,
};

use serde_json::{Value, json};

use crate::{assuan::unescape, conf, tern::Tern};

/// Directories searched after `PATH`: gpg-agent's own `PATH` is often minimal.
const EXTRA_DIRS: [&str; 5] = [
	"/usr/bin",
	"/usr/local/bin",
	"/opt/homebrew/bin",
	"/usr/local/MacGPG2/bin",
	"/opt/local/bin",
];

/// The first executable `name` on `PATH` or in [`EXTRA_DIRS`].
pub fn find_program(name: &str) -> Option<PathBuf> {
	let path = env::var_os("PATH").unwrap_or_default();
	env::split_paths(&path)
		.chain(EXTRA_DIRS.iter().map(PathBuf::from))
		.map(|dir| dir.join(name))
		.find(|p| is_executable(p))
}

/// Whether `path` is an executable file.
pub fn is_executable(path: &Path) -> bool {
	fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Runs `gpgconf` with `args`, its stdout on success.
fn gpgconf(args: &[&str]) -> Option<String> {
	let out = Command::new(find_program("gpgconf")?).args(args).output().ok()?;
	out.status
		.success()
		.then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// GnuPG's home directory.
pub fn homedir() -> PathBuf {
	if let Some(dir) = gpgconf(&["--list-dirs", "homedir"]) {
		let dir = unescape(dir.trim());
		if !dir.is_empty() {
			return PathBuf::from(dir);
		}
	}
	match env::var_os("GNUPGHOME") {
		Some(dir) if !dir.is_empty() => PathBuf::from(dir),
		_ => PathBuf::from(env::var_os("HOME").unwrap_or_default()).join(".gnupg"),
	}
}

/// gpg-agent's passphrase cache settings, from `gpgconf --list-options`.
pub fn cache() -> Value {
	let Some(list) = gpgconf(&["--list-options", "gpg-agent"]) else {
		return Value::Null;
	};
	// name:flags:level:description:type:alt-type:argname:default:argdef:value
	let field = |name: &str| {
		list.lines()
			.map(|l| l.split(':').collect::<Vec<_>>())
			.find(|f| f[0] == name)
			.map(|f| {
				let value = f
					.get(9)
					.filter(|v| !v.is_empty())
					.or(f.get(7))
					.copied()
					.unwrap_or("");
				value.to_owned()
			})
	};
	let number = |name: &str| field(name).and_then(|v| v.parse::<u64>().ok());
	json!({
		"default_ttl": number("default-cache-ttl"),
		"max_ttl": number("max-cache-ttl"),
		"ignore_cache_for_signing": field("ignore-cache-for-signing").is_some_and(|v| !v.is_empty() && v != "0"),
	})
}

/// This binary's canonical path.
fn own_exe() -> io::Result<PathBuf> {
	env::current_exe()?.canonicalize()
}

/// The configuration file and its text ("" when missing).
fn read_conf() -> io::Result<(PathBuf, String)> {
	let path = homedir().join("gpg-agent.conf");
	match fs::read_to_string(&path) {
		Ok(text) => Ok((path, text)),
		Err(err) if err.kind() == io::ErrorKind::NotFound => Ok((path, String::new())),
		Err(err) => Err(err),
	}
}

/// Replaces `path` with `text` through a rename, keeping its mode (0600 when new).
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
	let dir = path.parent().unwrap_or(Path::new("."));
	if !dir.exists() {
		fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
	}
	let mode = fs::metadata(path).map_or(0o600, |m| m.permissions().mode() & 0o7777);
	let tmp = path.with_extension("conf.pinentry-tern.tmp");
	let mut file = fs::OpenOptions::new()
		.write(true)
		.create(true)
		.truncate(true)
		.mode(mode)
		.open(&tmp)?;
	file.write_all(text.as_bytes())?;
	file.sync_all()?;
	fs::rename(&tmp, path)
}

/// Asks `question`; `-y` answers for the user, and no tty means no.
fn confirm(question: &str, yes: bool) -> Result<bool, i32> {
	if yes {
		return Ok(true);
	}
	// SAFETY: isatty only inspects the descriptor.
	if unsafe { libc::isatty(0) } != 1 {
		eprintln!("pinentry-tern: refusing to change gpg-agent.conf without a terminal; pass -y to confirm");
		return Err(2);
	}
	print!("{question} [y/N] ");
	io::stdout().flush().ok();
	let mut answer = String::new();
	io::stdin().lock().read_line(&mut answer).ok();
	Ok(matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

/// Tells a running gpg-agent to read its configuration again.
fn reload() {
	if gpgconf(&["--reload", "gpg-agent"]).is_some() {
		println!("Reloaded gpg-agent (cached passphrases may have been cleared).");
	} else {
		println!("Could not reload gpg-agent; it picks the change up on its next start.");
	}
}

/// `pinentry-tern install [-y]`.
pub fn install(yes: bool) -> i32 {
	let run = || -> io::Result<i32> {
		let exe = own_exe()?;
		let exe_str = exe.to_string_lossy();
		let (path, text) = read_conf()?;
		let Some(updated) = conf::install(&text, &exe_str) else {
			println!("Already installed: {} uses {exe_str}", path.display());
			return Ok(0);
		};
		let question = format!("Point gpg-agent at\n  {exe_str}\nby editing {}?", path.display());
		match confirm(&question, yes) {
			Ok(true) => {}
			Ok(false) => {
				println!("Nothing changed.");
				return Ok(1);
			}
			Err(code) => return Ok(code),
		}
		let backup = path.with_extension("conf.pinentry-tern.bak");
		if path.exists() && !backup.exists() {
			fs::copy(&path, &backup)?;
			println!("Backed up the original to {}", backup.display());
		}
		write_atomic(&path, &updated)?;
		println!("gpg-agent now uses {exe_str}");
		match conf::fallback(&updated) {
			Some(fallback) => println!("Outside Tern it falls back to {fallback}"),
			None => println!("Outside Tern it falls back to the system pinentry"),
		}
		reload();
		Ok(0)
	};
	run().unwrap_or_else(|err| {
		eprintln!("pinentry-tern: install failed: {err}");
		1
	})
}

/// `pinentry-tern uninstall [-y]`.
pub fn uninstall(yes: bool) -> i32 {
	let run = || -> io::Result<i32> {
		let (path, text) = read_conf()?;
		let Some(restored) = conf::uninstall(&text) else {
			println!("Not installed: {} has no pinentry-tern block", path.display());
			return Ok(0);
		};
		match confirm(&format!("Remove pinentry-tern from {}?", path.display()), yes) {
			Ok(true) => {}
			Ok(false) => {
				println!("Nothing changed.");
				return Ok(1);
			}
			Err(code) => return Ok(code),
		}
		write_atomic(&path, &restored)?;
		println!("Removed pinentry-tern from {}", path.display());
		match conf::effective_program(&restored) {
			Some(program) => println!("gpg-agent uses {program} again"),
			None => println!("gpg-agent uses its default pinentry again"),
		}
		reload();
		Ok(0)
	};
	run().unwrap_or_else(|err| {
		eprintln!("pinentry-tern: uninstall failed: {err}");
		1
	})
}

/// The state `status` reports.
pub fn status_json() -> Value {
	let exe = own_exe().ok();
	let home = homedir();
	let conf_path = home.join("gpg-agent.conf");
	let text = fs::read_to_string(&conf_path).unwrap_or_default();
	let program = conf::effective_program(&text).map(str::to_owned);
	let installed = match (&exe, &program) {
		(Some(exe), Some(program)) => Path::new(program).canonicalize().is_ok_and(|p| &p == exe),
		_ => false,
	};
	json!({
		"version": env!("CARGO_PKG_VERSION"),
		"exe": exe,
		"homedir": home,
		"conf": conf_path,
		"installed": installed,
		"pinentry_program": program,
		"fallback": crate::fallback::resolve(&text, exe.as_deref()),
		"tern": Tern::find().map(|t| t.exe),
		"cache": cache(),
	})
}

/// `pinentry-tern status [--json]`.
pub fn status(as_json: bool) -> i32 {
	let status = status_json();
	if as_json {
		println!("{status}");
		return 0;
	}
	let show = |v: &Value| match v {
		Value::Null => "-".to_owned(),
		Value::String(s) => s.clone(),
		other => other.to_string(),
	};
	for key in [
		"version",
		"exe",
		"conf",
		"installed",
		"pinentry_program",
		"fallback",
		"tern",
	] {
		println!("{key:>17}: {}", show(&status[key]));
	}
	let cache = &status["cache"];
	println!(
		"{:>17}: default {}s, max {}s{}",
		"cache",
		show(&cache["default_ttl"]),
		show(&cache["max_ttl"]),
		if cache["ignore_cache_for_signing"] == true {
			", ignored for signing"
		} else {
			""
		}
	);
	0
}
