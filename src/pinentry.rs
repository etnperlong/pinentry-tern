//! The pinentry gpg-agent starts: Tern's dialog when a person is attached,
//! the fallback pinentry otherwise.

use std::{
	env,
	ffi::{OsStr, OsString},
	fs, io,
	os::unix::net::{UnixListener, UnixStream},
	path::PathBuf,
	process, thread,
	time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::{
	assuan::{self, PromptError, Prompter, Reply, Request},
	fallback,
	ipc::{self, Channel},
	secure, setup,
	tern::{self, Tern},
};

/// How long the dialog may take to start and connect.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Runs as gpg-agent's pinentry; `args` are the ones after the program name.
pub fn run(args: &[OsString]) -> i32 {
	secure::harden();
	let user_data = env::var("PINENTRY_USER_DATA").ok().filter(|s| !s.is_empty());
	let (stdin, stdout) = (io::stdin(), io::stdout());
	let result = match attached_tern() {
		Some((tern, inspect)) => {
			let exe = env::current_exe()
				.and_then(|p| p.canonicalize())
				.unwrap_or_default();
			let mut prompter = TernPrompter {
				tern,
				inspect,
				exe,
				conn: None,
				cache: None,
			};
			assuan::serve(&mut stdin.lock(), &mut stdout.lock(), &mut prompter, user_data)
		}
		None => {
			let why = match fallback::exec(args) {
				Some(err) => format!("the fallback pinentry failed to start: {err}"),
				None => "no Tern window is attached and no fallback pinentry was found".to_owned(),
			};
			eprintln!("pinentry-tern: {why}");
			assuan::serve(
				&mut stdin.lock(),
				&mut stdout.lock(),
				&mut Unavailable(why),
				user_data,
			)
		}
	};
	i32::from(result.is_err())
}

/// `tern` and its `inspect` output, when a person has Tern attached.
fn attached_tern() -> Option<(Tern, Value)> {
	let tern = Tern::find()?;
	let inspect = tern.inspect()?;
	tern::has_viewer(&inspect).then_some((tern, inspect))
}

/// Refuses every dialog with the reason it can't show one.
struct Unavailable(String);

impl Prompter for Unavailable {
	fn getpin(&mut self, _: &Request) -> Result<Reply, PromptError> {
		Err(PromptError::Failed(self.0.clone()))
	}

	fn message(&mut self, _: &Request) -> Result<(), PromptError> {
		Err(PromptError::Failed(self.0.clone()))
	}
}

/// The dialog's pane and the conversation with it.
struct Conn {
	chan: Channel,
	block: u64,
}

/// Shows dialogs in a Tern pane, one pane for the whole gpg-agent session.
struct TernPrompter {
	tern: Tern,
	inspect: Value,
	exe: PathBuf,
	conn: Option<Conn>,
	/// gpg-agent's cache settings, read once.
	cache: Option<Value>,
}

/// Waits up to `timeout` for the dialog to connect.
fn accept(listener: &UnixListener, timeout: Duration) -> Option<UnixStream> {
	listener.set_nonblocking(true).ok()?;
	let deadline = Instant::now() + timeout;
	loop {
		match listener.accept() {
			Ok((stream, _)) => {
				stream.set_nonblocking(false).ok()?;
				return Some(stream);
			}
			Err(err) if err.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
				thread::sleep(Duration::from_millis(20));
			}
			Err(_) => return None,
		}
	}
}

/// `path` with the home directory written as `~`.
fn tilde(path: &str) -> String {
	match env::var("HOME") {
		Ok(home) if !home.is_empty() && path.starts_with(&home) => format!("~{}", &path[home.len()..]),
		_ => path.to_owned(),
	}
}

impl TernPrompter {
	/// The pane named by the request's hint, when it is live.
	fn hinted(&self, req: &Request) -> Option<(u64, String, String)> {
		let id = tern::hinted_pane(req.user_data.as_deref())?;
		tern::pane(&self.inspect, id).map(|(title, cwd)| (id, title, cwd))
	}

	/// Opens the dialog pane beside the requester (else the focused pane).
	fn open(&self, req: &Request) -> Result<Conn, PromptError> {
		let failed = |e: io::Error| PromptError::Failed(format!("cannot open the dialog socket: {e}"));
		let path = ipc::socket_dir()
			.map_err(failed)?
			.join(format!("{}.sock", process::id()));
		let _ = fs::remove_file(&path);
		let listener = UnixListener::bind(&path).map_err(failed)?;
		let target = self
			.hinted(req)
			.map_or_else(|| "@focused".to_owned(), |(id, ..)| id.to_string());
		let argv = [
			self.exe.as_os_str(),
			OsStr::new("ui"),
			OsStr::new("--socket"),
			path.as_os_str(),
		];
		let block = self.tern.split(&target, &argv);
		if let Some(block) = block {
			self.tern.focus(block);
		}
		let stream = block.and_then(|_| accept(&listener, CONNECT_TIMEOUT));
		let _ = fs::remove_file(&path);
		match (block, stream) {
			(Some(block), Some(stream)) => Ok(Conn {
				chan: Channel::new(stream),
				block,
			}),
			(Some(block), None) => {
				self.tern.close(block);
				Err(PromptError::Failed("the Tern dialog did not start".to_owned()))
			}
			(None, _) => Err(PromptError::Failed("could not open a Tern pane".to_owned())),
		}
	}

	/// Shows `req` and waits for the dialog's answer.
	fn ask(&mut self, req: &Request, kind: &str) -> Result<Value, PromptError> {
		let mut msg = req.to_json(kind);
		if let Some((_, title, cwd)) = self.hinted(req) {
			msg["requester"] = json!(format!("{title} · {}", tilde(&cwd)));
		}
		msg["cache"] = self.cache.get_or_insert_with(setup::cache).clone();
		if self.conn.is_none() {
			self.conn = Some(self.open(req)?);
		}
		let conn = self.conn.as_mut().expect("opened above");
		let timeout = (req.timeout > 0).then(|| Duration::from_secs(req.timeout));
		let answer = conn.chan.send(&msg).and_then(|()| conn.chan.recv(timeout));
		match answer {
			Ok(Some(reply)) => {
				if reply["type"] == "cancel" {
					self.conn = None;
				}
				Ok(reply)
			}
			// The pane was closed.
			Ok(None) => {
				self.conn = None;
				Err(PromptError::Cancelled)
			}
			Err(err) if err.kind() == io::ErrorKind::TimedOut => {
				let _ = conn.chan.send(&json!({"type": "timeout"}));
				self.conn = None;
				Err(PromptError::Timeout)
			}
			Err(err) => {
				if let Some(conn) = self.conn.take() {
					self.tern.close(conn.block);
				}
				Err(PromptError::Failed(format!("the Tern dialog failed: {err}")))
			}
		}
	}
}

impl Prompter for TernPrompter {
	fn getpin(&mut self, req: &Request) -> Result<Reply, PromptError> {
		let mut reply = self.ask(req, "getpin")?;
		match reply["type"].as_str() {
			Some("pin") => Ok(Reply {
				repeated: reply["repeated"] == true,
				pin: ipc::take_pin(&mut reply),
			}),
			Some("cancel") => Err(PromptError::Cancelled),
			_ => Err(PromptError::Failed(
				"unexpected answer from the dialog".to_owned(),
			)),
		}
	}

	fn message(&mut self, req: &Request) -> Result<(), PromptError> {
		match self.ask(req, "message")?["type"].as_str() {
			Some("ok") => Ok(()),
			_ => Err(PromptError::Cancelled),
		}
	}
}

impl Drop for TernPrompter {
	fn drop(&mut self) {
		if let Some(mut conn) = self.conn.take() {
			let _ = conn.chan.send(&json!({"type": "bye"}));
		}
	}
}
