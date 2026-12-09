//! `pinentry-tern ui`: the dialog in its own Tern pane.
//!
//! The passphrase never enters the surface document (which the session
//! daemon keeps, replays to every window and `tern capture` can read): the
//! field is sent one `•` per character, and the text lives only here.

use std::{
	io::{self, BufRead, Write},
	os::unix::net::UnixStream,
	path::Path,
	sync::mpsc,
	thread,
	time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use tern_sdk::{
	Font, Input, Options, Session, SurfaceOptions,
	keys::Key,
	ui::{self, Bound, Extent, Node, View},
};
use zeroize::Zeroizing;

use crate::{ipc::Channel, secure};

/// How long to wait for the first request.
const FIRST_REQUEST: Duration = Duration::from_secs(10);
/// The dialog card's widest, in character cells.
const CARD_WIDTH: f64 = 72.0;

/// What the dialog's controls report.
#[derive(Clone, Debug)]
enum Msg {
	Confirm,
	Deny,
	Focus(usize),
}

/// What the user's last action asks of the loop.
enum Step {
	Stay,
	Send(Value),
	SendPin,
}

/// The dialog's state.
struct Dialog {
	req: Value,
	/// The passphrase and its repetition.
	fields: [Zeroizing<String>; 2],
	field: usize,
	/// Waiting for gpg-agent to check the passphrase.
	busy: bool,
	mismatch: bool,
	hour12: bool,
}

/// `s` without a trailing colon and blanks, when it is not empty.
fn label(s: Option<&str>) -> Option<String> {
	let s = s?.trim().trim_end_matches(':').trim();
	(!s.is_empty()).then(|| s.replace('_', ""))
}

/// `secs` as `8 h`, `30 min` or `2 h 30 min`.
fn duration(secs: u64) -> String {
	let (h, m) = (secs / 3600, secs % 3600 / 60);
	match (h, m) {
		(0, 0) => format!("{secs} s"),
		(0, m) => format!("{m} min"),
		(h, 0) => format!("{h} h"),
		(h, m) => format!("{h} h {m} min"),
	}
}

/// Local wall-clock time `secs` from now, with the day when it isn't today.
fn clock(secs: u64, hour12: bool) -> String {
	let now = SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.map_or(0, |d| d.as_secs());
	let local = |t: u64| {
		// time_t is 64-bit on every supported target (64-bit Linux and macOS).
		let t: i64 = t.try_into().unwrap_or(i64::MAX);
		// SAFETY: localtime_r writes into the zeroed tm it is given.
		let mut tm: libc::tm = unsafe { std::mem::zeroed() };
		unsafe { libc::localtime_r(&t, &mut tm) };
		tm
	};
	let (today, at) = (local(now), local(now + secs));
	let time = if hour12 {
		let h = (at.tm_hour + 11) % 12 + 1;
		format!(
			"{h}:{:02} {}",
			at.tm_min,
			if at.tm_hour < 12 { "AM" } else { "PM" }
		)
	} else {
		format!("{:02}:{:02}", at.tm_hour, at.tm_min)
	};
	let days = (at.tm_year - today.tm_year) * 366 + at.tm_yday - today.tm_yday;
	match days {
		0 => time,
		1 => format!("{time} tomorrow"),
		_ => format!("{time} in {days} days"),
	}
}

/// How long the passphrase stays cached, from gpg-agent's settings.
fn cache_line(cache: &Value, hour12: bool) -> Option<String> {
	let ttl = cache["default_ttl"].as_u64()?;
	if ttl == 0 {
		return Some("Not cached: GnuPG asks again next time".to_owned());
	}
	let mut line = format!("{} after last use (until {})", duration(ttl), clock(ttl, hour12));
	if let Some(max) = cache["max_ttl"].as_u64().filter(|max| *max > ttl) {
		line.push_str(&format!(
			", at most {} (until {})",
			duration(max),
			clock(max, hour12)
		));
	}
	if cache["ignore_cache_for_signing"] == true {
		line.push_str("; signing always asks");
	}
	Some(line)
}

impl Dialog {
	fn new(req: Value, hour12: bool) -> Self {
		let mut dialog = Self {
			req: Value::Null,
			fields: Default::default(),
			field: 0,
			busy: false,
			mismatch: false,
			hour12,
		};
		dialog.load(req);
		dialog
	}

	/// Shows a new request (a retry after a wrong passphrase, or a new key).
	fn load(&mut self, req: Value) {
		self.req = req;
		self.fields.iter_mut().for_each(|f| f.clear());
		self.field = 0;
		self.busy = false;
		self.mismatch = false;
	}

	fn str(&self, key: &str) -> Option<&str> {
		self.req[key].as_str().filter(|s| !s.is_empty())
	}

	fn is_message(&self) -> bool {
		self.req["kind"] == "message"
	}

	fn repeats(&self) -> bool {
		self.str("repeat").is_some()
	}

	/// The focused field's node id.
	fn focus_id(&self) -> Option<&'static str> {
		match (self.is_message(), self.field) {
			(true, _) => None,
			(false, 0) => Some("main.center.dialog.pass"),
			(false, _) => Some("main.center.dialog.repeat"),
		}
	}

	/// Applies a key.
	fn key(&mut self, key: &Key) -> Step {
		if self.is_message() {
			return if key.is("enter") || key.is("escape") {
				Step::Send(json!({"type": "ok"}))
			} else {
				Step::Stay
			};
		}
		if key.is("escape") || key.is("ctrl+c") {
			return self.deny();
		}
		if self.busy {
			return Step::Stay;
		}
		let repeats = self.repeats();
		let field = &mut self.fields[self.field];
		match key.name.as_str() {
			"enter" => return self.confirm(),
			"tab" | "up" | "down" if repeats => self.field = 1 - self.field,
			"backspace" => {
				field.pop();
			}
			"u" | "w" if key.ctrl => field.clear(),
			"paste" => field.extend(
				key.text
					.as_deref()
					.unwrap_or_default()
					.chars()
					.filter(|c| !c.is_control()),
			),
			_ => match key.typed() {
				Some(text) => field.push_str(text),
				None => return Step::Stay,
			},
		}
		self.mismatch &= self.field == 1 && self.fields[1].is_empty();
		Step::Stay
	}

	fn confirm(&mut self) -> Step {
		if self.is_message() {
			return Step::Send(json!({"type": "ok"}));
		}
		if self.busy {
			return Step::Stay;
		}
		if self.repeats() && *self.fields[0] != *self.fields[1] {
			self.mismatch = true;
			self.fields[1].clear();
			self.field = 1;
			return Step::Stay;
		}
		self.busy = true;
		Step::SendPin
	}

	fn deny(&mut self) -> Step {
		if self.is_message() {
			return Step::Send(json!({"type": "ok"}));
		}
		Step::Send(json!({"type": "cancel"}))
	}

	/// A passphrase field showing one bullet per character.
	fn field(&self, i: usize, key: &'static str, placeholder: String) -> ui::Input<Msg> {
		let n = self.fields[i].chars().count();
		ui::input()
			.key(key)
			.text("•".repeat(n))
			.cursor(n)
			.placeholder(placeholder.clone())
			.aria(placeholder)
			.icon(if i == 0 { "key" } else { "lock" })
			.readonly(self.busy)
			.on_focus(Msg::Focus(i))
	}

	fn view(&self) -> View<Msg> {
		let message = self.is_message();
		let title = self.str("title").map_or_else(
			|| {
				if message {
					"GnuPG".to_owned()
				} else {
					"Unlock secret key".to_owned()
				}
			},
			str::to_owned,
		);
		let mut body: Vec<Node<Msg>> = Vec::new();
		let desc = self.str("desc").unwrap_or_default().lines().enumerate();
		body.push(
			ui::col()
				.key("desc")
				.gap("xs")
				.children(desc.map(|(i, line)| ui::text(line.to_owned()).key(i)))
				.into(),
		);
		let error = self.str("error").map(str::to_owned).or_else(|| {
			self.mismatch.then(|| {
				self.str("repeat_error")
					.unwrap_or("The passphrases do not match.")
					.to_owned()
			})
		});
		if let Some(error) = error {
			body.push(ui::text(ui::span(error).style("error")).key("error").into());
		}
		if !message {
			let prompt = label(self.str("prompt")).unwrap_or_else(|| "Passphrase".to_owned());
			body.push(self.field(0, "pass", prompt).into());
			if let Some(repeat) = label(self.str("repeat")) {
				body.push(self.field(1, "repeat", repeat).into());
			}
		}
		let mut facts = ui::kv().key("facts");
		if let Some(requester) = self.str("requester") {
			facts = facts.item("Requested by", requester.to_owned());
		}
		if let Some(keyinfo) = self.str("keyinfo") {
			let grip = keyinfo.split_once('/').map_or(keyinfo, |(_, grip)| grip);
			facts = facts.item("Keygrip", ui::span(grip.to_owned()).style("mono"));
		}
		if !message && let Some(cache) = cache_line(&self.req["cache"], self.hour12) {
			facts = facts.item("Cached for", cache);
		}
		body.push(facts.into());
		let actions = if message {
			ui::row().key("actions").justify("end").child(
				ui::button("OK")
					.key("ok")
					.variant("primary")
					.keys(["enter"])
					.on_click(Msg::Confirm),
			)
		} else {
			ui::row()
				.key("actions")
				.gap("sm")
				.justify("end")
				.child(ui::button("Deny").key("deny").keys(["esc"]).on_click(Msg::Deny))
				.child(
					ui::button("Confirm")
						.key("confirm")
						.variant("primary")
						.keys(["enter"])
						.busy(self.busy)
						.on_click(Msg::Confirm),
				)
		};
		body.push(actions.into());
		let requester = self.str("requester").unwrap_or("gpg-agent").to_owned();
		// Centered like a classic pinentry box. Stacks only justify to `between`
		// or `end`, and the region root draws as its children, so growing empty
		// stacks (kept as spacers) take the free room around the card; the card
		// asks for the full width (`basis`) and is capped at `CARD_WIDTH`.
		let card = ui::card()
			.key("dialog")
			.basis(1.0)
			.max(Bound::w(Extent::Ch(CARD_WIDTH)))
			.icon(if message { "shield" } else { "lock" })
			.head(title)
			.children(body);
		View::new().main(
			ui::col()
				.child(ui::col().key("above").grow(1.0))
				.child(
					ui::row()
						.key("center")
						.child(ui::row().key("left").grow(1.0))
						.child(card)
						.child(ui::row().key("right").grow(1.0)),
				)
				.child(ui::col().key("below").grow(1.0))
				.child(
					ui::toast("GnuPG is asking for your passphrase")
						.key("toast")
						.sub(requester)
						.tone("info"),
				),
		)
	}
}

/// Runs the dialog against the pinentry listening on `socket`.
pub fn run(socket: &Path) -> i32 {
	secure::harden();
	match dialog(socket) {
		Ok(()) => 0,
		Err(err) => {
			eprintln!("pinentry-tern ui: {err}");
			1
		}
	}
}

/// Connects and dispatches to the TSP dialog or the plain prompt.
fn dialog(socket: &Path) -> io::Result<()> {
	let mut chan = Channel::new(UnixStream::connect(socket)?);
	let first = match chan.recv(Some(FIRST_REQUEST))? {
		Some(msg) if msg["type"] == "request" => msg,
		_ => return Ok(()),
	};
	let options = Options::new()
		.app("pinentry-tern")
		.version(env!("CARGO_PKG_VERSION"));
	match Session::<Msg>::connect(options).map_err(io::Error::other)? {
		Some(session) => native(session, chan, first).map_err(io::Error::other),
		None => plain(chan, first),
	}
}

/// The dialog drawn by Tern.
fn native(mut session: Session<Msg>, mut chan: Channel, first: Value) -> Result<(), tern_sdk::Error> {
	let waker = session.waker();
	let (tx, rx) = mpsc::channel();
	let mut reader = Channel::new(chan.stream().try_clone()?);
	thread::spawn(move || {
		loop {
			let msg = reader.recv(None).ok().flatten();
			let end = msg.is_none();
			if tx.send(msg).is_err() {
				break;
			}
			if let Some(waker) = &waker {
				waker.wake();
			}
			if end {
				break;
			}
		}
	});
	let sf = session.open(
		SurfaceOptions::screen()
			.title("GnuPG passphrase")
			.font(Font::Sans)
			.keep(false)
			.closable(true),
	)?;
	let mut dialog = Dialog::new(first, session.caps().hour12);
	session.render(sf, dialog.view())?;
	let mut focused = dialog.focus_id();
	session.focus(sf, focused)?;
	'run: loop {
		let mut changed = true;
		let step = match session.next(Some(Duration::from_millis(500))) {
			Ok(Some(Input::Key(key))) => dialog.key(&key),
			Ok(Some(Input::Msg(Msg::Confirm, _))) => dialog.confirm(),
			Ok(Some(Input::Msg(Msg::Deny, _))) => dialog.deny(),
			Ok(Some(Input::Msg(Msg::Focus(i), _))) => {
				dialog.field = i;
				Step::Stay
			}
			// A wake-up, a timeout tick or an event the dialog doesn't use.
			Ok(_) => {
				changed = false;
				Step::Stay
			}
			Err(tern_sdk::Error::InputClosed) => break 'run,
			Err(err) => return Err(err),
		};
		match step {
			Step::Stay => {}
			Step::SendPin => {
				chan.send_pin(&dialog.fields[0], dialog.repeats())?;
				dialog.fields.iter_mut().for_each(|f| f.clear());
			}
			Step::Send(msg) => {
				chan.send(&msg)?;
				break 'run;
			}
		}
		for msg in rx.try_iter() {
			match msg {
				Some(msg) if msg["type"] == "request" => {
					dialog.load(msg);
					changed = true;
				}
				_ => break 'run,
			}
		}
		if changed {
			session.render(sf, dialog.view())?;
			if dialog.focus_id() != focused {
				focused = dialog.focus_id();
				session.focus(sf, focused)?;
			}
		}
	}
	session.close()
}

/// Reads one line from the terminal with echo off.
fn read_secret(prompt: &str) -> io::Result<Zeroizing<String>> {
	print!("{prompt}: ");
	io::stdout().flush()?;
	// SAFETY: termios calls on stdin with a zeroed struct they fill in.
	let mut saved: libc::termios = unsafe { std::mem::zeroed() };
	let tty = unsafe { libc::tcgetattr(0, &mut saved) } == 0;
	if tty {
		let mut quiet = saved;
		quiet.c_lflag &= !libc::ECHO;
		unsafe { libc::tcsetattr(0, libc::TCSANOW, &quiet) };
	}
	let mut bytes = Zeroizing::new(Vec::new());
	let read = io::stdin().lock().read_until(b'\n', &mut bytes);
	if tty {
		unsafe { libc::tcsetattr(0, libc::TCSANOW, &saved) };
	}
	println!();
	read?;
	while bytes.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
		bytes.pop();
	}
	Ok(Zeroizing::new(String::from_utf8_lossy(&bytes).into_owned()))
}

/// The dialog as plain terminal prompts, for a Tern with native surfaces off.
fn plain(mut chan: Channel, first: Value) -> io::Result<()> {
	let mut req = first;
	loop {
		let text = |key: &str| req[key].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
		println!("\n{}", text("title").unwrap_or_else(|| "GnuPG".to_owned()));
		if let Some(desc) = text("desc") {
			println!("{desc}");
		}
		if let Some(error) = text("error") {
			println!("! {error}");
		}
		if req["kind"] == "message" {
			print!("Press Enter to continue");
			io::stdout().flush()?;
			io::stdin().lock().read_line(&mut String::new())?;
			return chan.send(&json!({"type": "ok"}));
		}
		let pin = read_secret(&label(text("prompt").as_deref()).unwrap_or_else(|| "Passphrase".to_owned()))?;
		let repeat = label(text("repeat").as_deref());
		if let Some(repeat) = &repeat
			&& *read_secret(repeat)? != *pin
		{
			println!(
				"{}",
				text("repeat_error").unwrap_or_else(|| "The passphrases do not match.".to_owned())
			);
			continue;
		}
		chan.send_pin(&pin, repeat.is_some())?;
		match chan.recv(None)? {
			Some(msg) if msg["type"] == "request" => req = msg,
			_ => return Ok(()),
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn typed(text: &str) -> Key {
		Key {
			text: Some(text.to_owned()),
			..Key::named(text)
		}
	}

	fn dialog(extra: Value) -> Dialog {
		let mut req = json!({"type": "request", "kind": "getpin", "prompt": "Passphrase:"});
		req.as_object_mut()
			.unwrap()
			.extend(extra.as_object().unwrap().clone());
		Dialog::new(req, false)
	}

	/// The props of node `id` in the dialog's main region.
	fn props(view: &View<Msg>, path: &[usize]) -> Value {
		// main → the centering row (after the top spacer) → the card (after the left spacer).
		let mut node = &view.regions()[0].unwrap().child_nodes()[1].child_nodes()[1];
		for i in path {
			node = &node.child_nodes()[*i];
		}
		Value::Object(node.props().clone())
	}

	#[test]
	fn shows_bullets_never_the_passphrase() {
		let mut d = dialog(json!({}));
		for c in ["s", "3", "é"] {
			d.key(&typed(c));
		}
		d.key(&Key::named("backspace"));
		d.key(&typed("!"));
		assert_eq!(*d.fields[0], "s3!");
		let view = d.view();
		// The card holds the description first, then the field.
		let field = props(&view, &[1]);
		assert_eq!(field["text"], "•••");
		assert_eq!(field["cursor"], 3);
		assert!(!serde_json::to_string(&field).unwrap().contains("s3!"));
	}

	#[test]
	fn confirms_once_and_cancels() {
		let mut d = dialog(json!({}));
		d.key(&typed("x"));
		assert!(matches!(d.key(&Key::named("enter")), Step::SendPin));
		assert!(
			matches!(d.confirm(), Step::Stay),
			"a second click while busy sends nothing"
		);
		let Step::Send(msg) = d.key(&Key::named("escape")) else {
			panic!("escape cancels")
		};
		assert_eq!(msg["type"], "cancel");
		d.load(json!({"type": "request", "kind": "getpin", "error": "Bad passphrase"}));
		assert!(!d.busy && d.fields[0].is_empty());
	}

	#[test]
	fn repeat_must_match() {
		let mut d = dialog(json!({"repeat": "Repeat:"}));
		d.key(&typed("a"));
		d.key(&Key::named("tab"));
		d.key(&typed("b"));
		assert!(matches!(d.confirm(), Step::Stay));
		assert!(d.mismatch && d.field == 1 && d.fields[1].is_empty());
		d.key(&typed("a"));
		assert!(matches!(d.confirm(), Step::SendPin));
	}

	#[test]
	fn messages_take_one_answer() {
		let mut d = dialog(json!({"kind": "message", "desc": "Card removed"}));
		let Step::Send(msg) = d.key(&Key::named("escape")) else {
			panic!("escape answers")
		};
		assert_eq!(msg["type"], "ok");
	}

	#[test]
	fn formats_durations_and_cache() {
		assert_eq!(duration(28800), "8 h");
		assert_eq!(duration(5400), "1 h 30 min");
		assert_eq!(duration(600), "10 min");
		let line = cache_line(&json!({"default_ttl": 28800, "max_ttl": 43200}), false).unwrap();
		assert!(line.starts_with("8 h after last use (until "), "{line}");
		assert!(line.contains(", at most 12 h (until "), "{line}");
		assert_eq!(
			cache_line(&json!({"default_ttl": 0}), false).unwrap(),
			"Not cached: GnuPG asks again next time"
		);
		assert_eq!(cache_line(&Value::Null, false), None);
	}
}
