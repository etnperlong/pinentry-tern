//! The `tern` command line: finding it, asking what is attached, splitting panes.

use std::{
	env,
	ffi::OsStr,
	io::Read,
	path::PathBuf,
	process::{Command, Stdio},
	thread,
	time::{Duration, Instant},
};

use serde_json::Value;

use crate::setup;

/// How long one `tern` call may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(5);

/// Client kinds that are not a person looking at a window.
const HEADLESS_CLIENTS: [&str; 2] = ["cli", "script"];

/// The `tern` executable.
pub struct Tern {
	pub exe: PathBuf,
}

impl Tern {
	/// `$TERN_EXE`, `tern` on `PATH`, or `~/.local/bin/tern`.
	pub fn find() -> Option<Self> {
		let home = env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/bin/tern"));
		env::var_os("TERN_EXE")
			.map(PathBuf::from)
			.filter(|p| setup::is_executable(p))
			.or_else(|| setup::find_program("tern"))
			.or_else(|| home.filter(|p| setup::is_executable(p)))
			.map(|exe| Self { exe })
	}

	/// Runs `tern args…`, its stdout on success within [`CALL_TIMEOUT`].
	fn call<I, S>(&self, args: I) -> Option<String>
	where
		I: IntoIterator<Item = S>,
		S: AsRef<OsStr>,
	{
		let mut child = Command::new(&self.exe)
			.args(args)
			.stdin(Stdio::null())
			.stdout(Stdio::piped())
			.stderr(Stdio::null())
			.spawn()
			.ok()?;
		let mut stdout = child.stdout.take()?;
		let reader = thread::spawn(move || {
			let mut out = String::new();
			stdout.read_to_string(&mut out).map(|_| out)
		});
		let deadline = Instant::now() + CALL_TIMEOUT;
		let status = loop {
			match child.try_wait() {
				Ok(Some(status)) => break status,
				Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
				_ => {
					let _ = child.kill();
					let _ = child.wait();
					return None;
				}
			}
		};
		let out = reader.join().ok()?.ok()?;
		status.success().then_some(out)
	}

	/// `tern inspect --json`.
	pub fn inspect(&self) -> Option<Value> {
		serde_json::from_str(&self.call(["inspect", "--json"])?).ok()
	}

	/// Opens a block below `target` running `argv`; its id.
	pub fn split(&self, target: &str, argv: &[&OsStr]) -> Option<u64> {
		let mut args: Vec<&OsStr> = vec![
			"split".as_ref(),
			target.as_ref(),
			"down".as_ref(),
			"--json".as_ref(),
			"--".as_ref(),
		];
		args.extend_from_slice(argv);
		let out: Value = serde_json::from_str(&self.call(args)?).ok()?;
		out["block"].as_u64()
	}

	/// Closes block `id`.
	pub fn close(&self, id: u64) {
		self.call(["close", &id.to_string()]);
	}

	/// Shows block `id` in its window and gives it the keys.
	pub fn focus(&self, id: u64) {
		self.call(["focus", &id.to_string()]);
	}
}

/// Whether a person has a window, web or phone client attached.
pub fn has_viewer(inspect: &Value) -> bool {
	inspect["clients"].as_array().is_some_and(|clients| {
		clients
			.iter()
			.any(|c| c["kind"].as_str().is_some_and(|k| !HEADLESS_CLIENTS.contains(&k)))
	})
}

/// The pane id in a `PINENTRY_USER_DATA` hint (`tern-pane:<id>`).
pub fn hinted_pane(user_data: Option<&str>) -> Option<u64> {
	user_data?.strip_prefix("tern-pane:")?.trim().parse().ok()
}

/// The live pane `id`: its title and directory.
pub fn pane(inspect: &Value, id: u64) -> Option<(String, String)> {
	let pane = inspect["panes"]
		.as_array()?
		.iter()
		.find(|p| p["pane"].as_u64() == Some(id))?;
	Some((
		pane["title"].as_str().unwrap_or_default().to_owned(),
		pane["cwd"].as_str().unwrap_or_default().to_owned(),
	))
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn only_people_count_as_viewers() {
		assert!(!has_viewer(
			&json!({"clients": [{"kind": "cli"}, {"kind": "script"}]})
		));
		assert!(has_viewer(
			&json!({"clients": [{"kind": "cli"}, {"kind": "remote"}]})
		));
		assert!(!has_viewer(&json!({})));
	}

	#[test]
	fn reads_pane_hints_and_panes() {
		assert_eq!(hinted_pane(Some("tern-pane:115964116993")), Some(115964116993));
		assert_eq!(hinted_pane(Some("other")), None);
		assert_eq!(hinted_pane(Some("tern-pane:x")), None);
		let inspect = json!({"panes": [{"pane": 7, "title": "omp", "cwd": "/w"}]});
		assert_eq!(pane(&inspect, 7), Some(("omp".into(), "/w".into())));
		assert_eq!(pane(&inspect, 8), None);
	}
}
