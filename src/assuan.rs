//! The pinentry side of the Assuan protocol gpg-agent speaks on stdio.
//!
//! Dialogs go through a [`Prompter`]; `CONFIRM` with two buttons is always
//! refused, since any process of the same user can click a Tern button with
//! `tern send` and a yes/no answer carries no secret to check.

use std::io::{self, BufRead, Write};

use serde_json::{Value, json};
use zeroize::Zeroizing;

/// `GPG_ERR_SOURCE_PINENTRY << 24`.
const SOURCE: u32 = 5 << 24;
/// `GPG_ERR_CANCELED`.
const CANCELED: u32 = SOURCE | 99;
/// `GPG_ERR_TIMEOUT`.
const TIMEOUT: u32 = SOURCE | 62;
/// `GPG_ERR_GENERAL`.
const GENERAL: u32 = SOURCE | 1;
/// `GPG_ERR_ASS_UNKNOWN_CMD`.
const UNKNOWN_CMD: u32 = SOURCE | 275;
/// `GPG_ERR_ASS_PARAMETER`.
const PARAMETER: u32 = SOURCE | 280;
/// Longest `D` payload per line; Assuan caps lines at 1000 bytes.
const DATA_CHUNK: usize = 900;

/// What one dialog shows, as gpg-agent set it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
	pub title: Option<String>,
	pub desc: Option<String>,
	pub prompt: Option<String>,
	/// One-shot: cleared after each `GETPIN`.
	pub error: Option<String>,
	pub keyinfo: Option<String>,
	/// Set when a new passphrase must be typed twice; the label of the second field.
	pub repeat: Option<String>,
	pub repeat_error: Option<String>,
	/// Seconds; 0 waits forever.
	pub timeout: u64,
	/// `PINENTRY_USER_DATA` from the requesting gpg.
	pub user_data: Option<String>,
}

impl Request {
	/// The request as the dialog receives it.
	pub fn to_json(&self, kind: &str) -> Value {
		json!({
			"type": "request",
			"kind": kind,
			"title": self.title,
			"desc": self.desc,
			"prompt": self.prompt,
			"error": self.error,
			"keyinfo": self.keyinfo,
			"repeat": self.repeat,
			"repeat_error": self.repeat_error,
			"timeout": self.timeout,
		})
	}
}

/// A passphrase the user entered.
pub struct Reply {
	pub pin: Zeroizing<String>,
	/// Typed twice and matching (`SETREPEAT`).
	pub repeated: bool,
}

/// Why a dialog gave no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum PromptError {
	Cancelled,
	Timeout,
	Failed(String),
}

/// Shows dialogs.
pub trait Prompter {
	/// Asks for a passphrase.
	fn getpin(&mut self, req: &Request) -> Result<Reply, PromptError>;
	/// Shows a notice with one button.
	fn message(&mut self, req: &Request) -> Result<(), PromptError>;
}

/// Decodes Assuan `%XX` escapes.
pub fn unescape(s: &str) -> String {
	let bytes = s.as_bytes();
	let mut out = Vec::with_capacity(bytes.len());
	let mut i = 0;
	while i < bytes.len() {
		if bytes[i] == b'%'
			&& let Some(hex) = s.get(i + 1..i + 3)
			&& let Ok(b) = u8::from_str_radix(hex, 16)
		{
			out.push(b);
			i += 3;
		} else {
			out.push(bytes[i]);
			i += 1;
		}
	}
	String::from_utf8_lossy(&out).into_owned()
}

/// Writes `data` as `D` lines, escaping `%`, CR and LF.
fn write_data(out: &mut impl Write, data: &str) -> io::Result<()> {
	let mut line = Zeroizing::new(String::with_capacity(DATA_CHUNK + 8));
	for ch in data.chars() {
		match ch {
			'%' => line.push_str("%25"),
			'\r' => line.push_str("%0D"),
			'\n' => line.push_str("%0A"),
			c => line.push(c),
		}
		if line.len() >= DATA_CHUNK {
			out.write_all(b"D ")?;
			out.write_all(line.as_bytes())?;
			out.write_all(b"\n")?;
			line.clear();
		}
	}
	if !line.is_empty() {
		out.write_all(b"D ")?;
		out.write_all(line.as_bytes())?;
		out.write_all(b"\n")?;
	}
	Ok(())
}

/// Writes the `ERR` line for a dialog that gave no answer.
fn write_prompt_error(out: &mut impl Write, err: &PromptError) -> io::Result<()> {
	match err {
		PromptError::Cancelled => writeln!(out, "ERR {CANCELED} Operation cancelled <Pinentry>"),
		PromptError::Timeout => writeln!(out, "ERR {TIMEOUT} Timeout <Pinentry>"),
		PromptError::Failed(why) => {
			writeln!(out, "ERR {GENERAL} {} <Pinentry>", why.replace(['\r', '\n'], " "))
		}
	}
}

/// `Some(text)` for a non-empty argument.
fn text_arg(arg: &str) -> Option<String> {
	(!arg.is_empty()).then(|| unescape(arg))
}

/// Serves gpg-agent until `BYE` or the end of input. `user_data` is
/// `PINENTRY_USER_DATA` from the environment, which an `OPTION` may replace.
pub fn serve(
	input: &mut impl BufRead,
	out: &mut impl Write,
	prompter: &mut impl Prompter,
	user_data: Option<String>,
) -> io::Result<()> {
	let mut req = Request {
		user_data,
		..Request::default()
	};
	writeln!(out, "OK Pleased to meet you")?;
	out.flush()?;
	let mut raw = Vec::new();
	loop {
		raw.clear();
		if input.read_until(b'\n', &mut raw)? == 0 {
			return Ok(());
		}
		let line = String::from_utf8_lossy(&raw);
		let line = line.trim_end_matches(['\r', '\n']);
		if line.is_empty() || line.starts_with('#') {
			continue;
		}
		let (cmd, arg) = line.split_once(' ').unwrap_or((line, ""));
		match cmd.to_ascii_uppercase().as_str() {
			"OPTION" => {
				let arg = arg.trim();
				let (name, value) = arg
					.split_once('=')
					.or_else(|| arg.split_once(' '))
					.unwrap_or((arg, ""));
				if name.trim() == "pinentry-user-data" && !value.trim().is_empty() {
					req.user_data = Some(unescape(value.trim()));
				}
				writeln!(out, "OK")?;
			}
			"GETINFO" => {
				match arg.trim() {
					"version" => writeln!(out, "D {}", env!("CARGO_PKG_VERSION"))?,
					"pid" => writeln!(out, "D {}", std::process::id())?,
					"flavor" => writeln!(out, "D tern")?,
					"ttyinfo" => writeln!(out, "D - - - - 0/0 -")?,
					_ => {
						writeln!(out, "ERR {PARAMETER} Parameter error <Pinentry>")?;
						out.flush()?;
						continue;
					}
				}
				writeln!(out, "OK")?;
			}
			"SETDESC" => {
				req.desc = text_arg(arg);
				writeln!(out, "OK")?;
			}
			"SETPROMPT" => {
				req.prompt = text_arg(arg);
				writeln!(out, "OK")?;
			}
			"SETTITLE" => {
				req.title = text_arg(arg);
				writeln!(out, "OK")?;
			}
			"SETERROR" => {
				req.error = text_arg(arg);
				writeln!(out, "OK")?;
			}
			"SETKEYINFO" => {
				req.keyinfo = text_arg(arg).filter(|k| k != "--clear");
				writeln!(out, "OK")?;
			}
			"SETREPEAT" => {
				req.repeat = Some(text_arg(arg).unwrap_or_else(|| "Repeat".to_owned()));
				writeln!(out, "OK")?;
			}
			"SETREPEATERROR" => {
				req.repeat_error = text_arg(arg);
				writeln!(out, "OK")?;
			}
			"SETTIMEOUT" => {
				req.timeout = arg.trim().parse().unwrap_or(0);
				writeln!(out, "OK")?;
			}
			"GETPIN" => {
				match prompter.getpin(&req) {
					Ok(reply) => {
						if reply.repeated {
							writeln!(out, "S PIN_REPEATED")?;
						}
						write_data(out, &reply.pin)?;
						writeln!(out, "OK")?;
					}
					Err(err) => write_prompt_error(out, &err)?,
				}
				req.error = None;
			}
			"CONFIRM" => {
				if arg.split_whitespace().any(|a| a == "--one-button") {
					match prompter.message(&req) {
						Ok(()) => writeln!(out, "OK")?,
						Err(err) => write_prompt_error(out, &err)?,
					}
				} else {
					write_prompt_error(out, &PromptError::Cancelled)?;
				}
				req.error = None;
			}
			"MESSAGE" => {
				match prompter.message(&req) {
					Ok(()) => writeln!(out, "OK")?,
					Err(err) => write_prompt_error(out, &err)?,
				}
				req.error = None;
			}
			"RESET" => {
				req = Request {
					user_data: req.user_data.take(),
					..Request::default()
				};
				writeln!(out, "OK")?;
			}
			"BYE" => {
				writeln!(out, "OK closing connection")?;
				out.flush()?;
				return Ok(());
			}
			// Accepted and ignored: labels, quality bars, generators, caching hints.
			"NOP"
			| "CANCEL"
			| "END"
			| "SETOK"
			| "SETCANCEL"
			| "SETNOTOK"
			| "SETQUALITYBAR"
			| "SETQUALITYBAR_TT"
			| "SETGENPIN"
			| "SETGENPIN_TT"
			| "SETREPEATOK"
			| "CLEARPASSPHRASE"
			| "SETCONSTRAINTS"
			| "SETFORMATTED_PASSPHRASE" => writeln!(out, "OK")?,
			_ => writeln!(out, "ERR {UNKNOWN_CMD} Unknown IPC command <Pinentry>")?,
		}
		out.flush()?;
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Records requests and answers from a script.
	struct Script {
		pins: Vec<Result<&'static str, PromptError>>,
		seen: Vec<Request>,
		messages: usize,
	}

	impl Prompter for Script {
		fn getpin(&mut self, req: &Request) -> Result<Reply, PromptError> {
			self.seen.push(req.clone());
			self.pins.remove(0).map(|pin| Reply {
				pin: Zeroizing::new(pin.to_owned()),
				repeated: req.repeat.is_some(),
			})
		}

		fn message(&mut self, req: &Request) -> Result<(), PromptError> {
			self.seen.push(req.clone());
			self.messages += 1;
			Ok(())
		}
	}

	fn run(input: &str, pins: Vec<Result<&'static str, PromptError>>) -> (String, Script) {
		let mut script = Script {
			pins,
			seen: Vec::new(),
			messages: 0,
		};
		let mut out = Vec::new();
		serve(&mut input.as_bytes(), &mut out, &mut script, None).unwrap();
		(String::from_utf8(out).unwrap(), script)
	}

	#[test]
	fn answers_getpin_with_escaped_data_and_clears_the_error() {
		let (out, script) = run(
			"OPTION ttyname=/dev/pts/1\nSETDESC Unlock%0A%22Key%22\nSETERROR Bad passphrase\nGETPIN\nGETPIN\nBYE\n",
			vec![Ok("p%s\nw"), Ok("x")],
		);
		assert_eq!(
			out,
			"OK Pleased to meet you\nOK\nOK\nOK\nD p%25s%0Aw\nOK\nD x\nOK\nOK closing connection\n"
		);
		assert_eq!(script.seen[0].desc.as_deref(), Some("Unlock\n\"Key\""));
		assert_eq!(script.seen[0].error.as_deref(), Some("Bad passphrase"));
		assert_eq!(script.seen[1].error, None);
	}

	#[test]
	fn reports_cancel_timeout_and_repeat() {
		let (out, _) = run(
			"GETPIN\nGETPIN\nSETREPEAT\nGETPIN\n",
			vec![Err(PromptError::Cancelled), Err(PromptError::Timeout), Ok("n")],
		);
		let lines: Vec<&str> = out.lines().collect();
		assert_eq!(lines[1], "ERR 83886179 Operation cancelled <Pinentry>");
		assert_eq!(lines[2], "ERR 83886142 Timeout <Pinentry>");
		assert_eq!(&lines[4..], ["S PIN_REPEATED", "D n", "OK"]);
	}

	#[test]
	fn refuses_two_button_confirm_but_shows_messages() {
		let (out, script) = run("CONFIRM\nCONFIRM --one-button\nMESSAGE\n", vec![]);
		let lines: Vec<&str> = out.lines().collect();
		assert_eq!(lines[1], "ERR 83886179 Operation cancelled <Pinentry>");
		assert_eq!(lines[2..], ["OK", "OK"]);
		assert_eq!(script.messages, 2);
	}

	#[test]
	fn takes_user_data_from_options_and_rejects_unknown_commands() {
		let (out, script) = run(
			"OPTION pinentry-user-data=tern-pane:42\nFROB\nGETPIN\n",
			vec![Ok("")],
		);
		assert!(out.contains("ERR 83886355 Unknown IPC command"));
		assert_eq!(script.seen[0].user_data.as_deref(), Some("tern-pane:42"));
	}

	#[test]
	fn splits_long_data_lines() {
		let pin = "a".repeat(2000);
		let mut out = Vec::new();
		write_data(&mut out, &pin).unwrap();
		let out = String::from_utf8(out).unwrap();
		assert!(out.lines().all(|l| l.len() <= 1000 && l.starts_with("D ")));
		assert_eq!(out.lines().map(|l| l.len() - 2).sum::<usize>(), 2000);
	}

	#[test]
	fn unescapes_utf8_and_leaves_stray_percents() {
		assert_eq!(unescape("caf%C3%A9 100% %ZZ"), "café 100% %ZZ");
	}
}
