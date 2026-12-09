//! JSON lines between the pinentry (gpg-agent's child) and its dialog
//! (`pinentry-tern ui`, running in a Tern pane), over a Unix socket in a
//! directory only this user can enter.
//!
//! pinentry → dialog: `{"type":"request",…}`, `{"type":"bye"}`, `{"type":"timeout"}`.
//! dialog → pinentry: `{"type":"pin","pin":…,"repeated":…}`, `{"type":"cancel"}`, `{"type":"ok"}`.

use std::{
	env, fs,
	io::{self, BufRead, BufReader, Write},
	os::unix::{
		fs::{DirBuilderExt, MetadataExt, PermissionsExt},
		net::UnixStream,
	},
	path::PathBuf,
	time::Duration,
};

use serde_json::Value;
use zeroize::Zeroizing;

/// `$XDG_RUNTIME_DIR/pinentry-tern-<uid>` (else under the temp dir), mode 0700.
pub fn socket_dir() -> io::Result<PathBuf> {
	// SAFETY: getuid has no preconditions.
	let uid = unsafe { libc::getuid() };
	let base = env::var_os("XDG_RUNTIME_DIR")
		.map(PathBuf::from)
		.filter(|p| p.is_dir())
		.unwrap_or_else(env::temp_dir);
	let dir = base.join(format!("pinentry-tern-{uid}"));
	match fs::DirBuilder::new().mode(0o700).create(&dir) {
		Ok(()) => {}
		Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {}
		Err(err) => return Err(err),
	}
	let meta = fs::symlink_metadata(&dir)?;
	if !meta.is_dir() || meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 {
		return Err(io::Error::new(
			io::ErrorKind::PermissionDenied,
			format!("{} is not a private directory of this user", dir.display()),
		));
	}
	Ok(dir)
}

/// One end of the conversation.
pub struct Channel {
	reader: BufReader<UnixStream>,
}

impl Channel {
	pub fn new(stream: UnixStream) -> Self {
		Self {
			reader: BufReader::new(stream),
		}
	}

	/// The socket, to clone for a reader thread.
	pub fn stream(&self) -> &UnixStream {
		self.reader.get_ref()
	}

	/// Sends one message.
	pub fn send(&mut self, msg: &Value) -> io::Result<()> {
		let mut line = Zeroizing::new(msg.to_string());
		line.push('\n');
		self.reader.get_mut().write_all(line.as_bytes())
	}

	/// Sends a passphrase without leaving copies in unzeroed buffers.
	pub fn send_pin(&mut self, pin: &str, repeated: bool) -> io::Result<()> {
		let quoted = Zeroizing::new(serde_json::to_string(pin).map_err(io::Error::other)?);
		let line = Zeroizing::new(format!(
			"{{\"type\":\"pin\",\"repeated\":{repeated},\"pin\":{}}}\n",
			*quoted
		));
		self.reader.get_mut().write_all(line.as_bytes())
	}

	/// The next message: `Ok(None)` at the end of the stream, `TimedOut`
	/// after `timeout`.
	pub fn recv(&mut self, timeout: Option<Duration>) -> io::Result<Option<Value>> {
		// macOS refuses socket options once the peer has hung up (EINVAL);
		// the read below then sees the end of the stream.
		if let Err(err) = self.reader.get_ref().set_read_timeout(timeout)
			&& err.kind() != io::ErrorKind::InvalidInput
		{
			return Err(err);
		}
		let mut line = Zeroizing::new(String::new());
		match self.reader.read_line(&mut line) {
			Ok(0) => Ok(None),
			Ok(_) => serde_json::from_str(&line)
				.map(Some)
				.map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
			Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
				Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time"))
			}
			Err(err) => Err(err),
		}
	}
}

/// Moves the `pin` field out of `msg`.
pub fn take_pin(msg: &mut Value) -> Zeroizing<String> {
	match msg.get_mut("pin").map(Value::take) {
		Some(Value::String(pin)) => Zeroizing::new(pin),
		_ => Zeroizing::new(String::new()),
	}
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::*;

	#[test]
	fn round_trips_messages_and_times_out() {
		let (a, b) = UnixStream::pair().unwrap();
		let (mut a, mut b) = (Channel::new(a), Channel::new(b));
		a.send(&json!({"type": "pin", "pin": "p\"w\n"})).unwrap();
		let mut msg = b.recv(None).unwrap().unwrap();
		assert_eq!(*take_pin(&mut msg), "p\"w\n");
		assert_eq!(msg["pin"], Value::Null);
		let err = b.recv(Some(Duration::from_millis(20))).unwrap_err();
		assert_eq!(err.kind(), io::ErrorKind::TimedOut);
		drop(a);
		assert!(b.recv(None).unwrap().is_none());
	}
}
