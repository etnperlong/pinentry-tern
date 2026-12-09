//! `gpg-agent.conf` edits as pure text transforms.
//!
//! `install` comments out every active `pinentry-program` line with
//! [`DISABLED`] and appends a marked block; `uninstall` drops the block and
//! uncomments those lines, so only lines this tool wrote ever change.

/// Opens the block this tool owns.
pub const BEGIN: &str = "# BEGIN pinentry-tern";
/// Closes the block this tool owns.
pub const END: &str = "# END pinentry-tern";
/// Prefix of a `pinentry-program` line this tool disabled.
pub const DISABLED: &str = "#pinentry-tern# ";

/// The value of `line` when it is a `pinentry-program` option.
fn program_of(line: &str) -> Option<&str> {
	let rest = line.trim_start().strip_prefix("pinentry-program")?;
	if !rest.starts_with(char::is_whitespace) {
		return None;
	}
	let value = rest.trim();
	let value = value
		.strip_prefix('"')
		.and_then(|v| v.strip_suffix('"'))
		.unwrap_or(value);
	(!value.is_empty()).then_some(value)
}

/// The `pinentry-program` gpg-agent uses: the last active one.
pub fn effective_program(text: &str) -> Option<&str> {
	text.lines().filter_map(program_of).next_back()
}

/// The pinentry that was active before `install`: the last disabled one.
pub fn fallback(text: &str) -> Option<&str> {
	text.lines()
		.filter_map(|l| l.strip_prefix(DISABLED))
		.filter_map(program_of)
		.next_back()
}

/// Whether the block is present.
pub fn has_block(text: &str) -> bool {
	text.lines().any(|l| l.trim_end() == BEGIN)
}

/// `text` without the block, line by line.
fn without_block(text: &str) -> Vec<&str> {
	let mut inside = false;
	text.lines()
		.filter(|line| match line.trim_end() {
			BEGIN => {
				inside = true;
				false
			}
			END if inside => {
				inside = false;
				false
			}
			_ => !inside,
		})
		.collect()
}

/// Joins lines with a trailing newline (none for no lines).
fn join(lines: &[String]) -> String {
	let mut out = lines.join("\n");
	if !out.is_empty() {
		out.push('\n');
	}
	out
}

/// `text` pointing gpg-agent at `exe`, or `None` when it already does.
pub fn install(text: &str, exe: &str) -> Option<String> {
	if has_block(text) && effective_program(text) == Some(exe) {
		return None;
	}
	let mut lines: Vec<String> = without_block(text)
		.into_iter()
		.map(|line| {
			if program_of(line).is_some() {
				format!("{DISABLED}{line}")
			} else {
				line.to_owned()
			}
		})
		.collect();
	lines.push(BEGIN.to_owned());
	lines.push(format!("pinentry-program {exe}"));
	lines.push(END.to_owned());
	Some(join(&lines))
}

/// `text` as it was before `install`, or `None` when nothing is installed.
pub fn uninstall(text: &str) -> Option<String> {
	if !has_block(text) && !text.lines().any(|l| l.starts_with(DISABLED)) {
		return None;
	}
	let lines: Vec<String> = without_block(text)
		.into_iter()
		.map(|line| line.strip_prefix(DISABLED).unwrap_or(line).to_owned())
		.collect();
	Some(join(&lines))
}

#[cfg(test)]
mod tests {
	use super::*;

	const EXE: &str = "/home/u/.local/bin/pinentry-tern";

	#[test]
	fn installs_into_an_empty_file_and_round_trips() {
		let installed = install("", EXE).unwrap();
		assert_eq!(installed, format!("{BEGIN}\npinentry-program {EXE}\n{END}\n"));
		assert_eq!(effective_program(&installed), Some(EXE));
		assert_eq!(fallback(&installed), None);
		assert_eq!(uninstall(&installed).unwrap(), "");
	}

	#[test]
	fn disables_previous_programs_and_restores_them_exactly() {
		let original = "default-cache-ttl 600\npinentry-program /usr/bin/pinentry-gtk\n  pinentry-program \"/opt/p\"\n# pinentry-program /commented\n";
		let installed = install(original, EXE).unwrap();
		assert!(installed.contains(&format!("{DISABLED}pinentry-program /usr/bin/pinentry-gtk")));
		assert!(installed.contains("# pinentry-program /commented\n"));
		assert_eq!(effective_program(&installed), Some(EXE));
		assert_eq!(fallback(&installed), Some("/opt/p"));
		assert_eq!(uninstall(&installed).unwrap(), original);
	}

	#[test]
	fn is_idempotent_and_moves_to_a_new_path() {
		let once = install("a 1\n", EXE).unwrap();
		assert_eq!(install(&once, EXE), None);
		let moved = install(&once, "/new/pinentry-tern").unwrap();
		assert_eq!(moved.matches(BEGIN).count(), 1);
		assert_eq!(effective_program(&moved), Some("/new/pinentry-tern"));
		assert_eq!(uninstall(&moved).unwrap(), "a 1\n");
	}

	#[test]
	fn reinstalls_when_a_later_line_overrides_the_block() {
		let once = install("", EXE).unwrap();
		let overridden = format!("{once}pinentry-program /usr/bin/pinentry-mac\n");
		let again = install(&overridden, EXE).unwrap();
		assert_eq!(effective_program(&again), Some(EXE));
		assert_eq!(fallback(&again), Some("/usr/bin/pinentry-mac"));
	}

	#[test]
	fn uninstall_leaves_foreign_files_alone() {
		assert_eq!(uninstall("pinentry-program /x\n"), None);
		assert_eq!(uninstall(""), None);
	}

	#[test]
	fn ignores_options_that_only_share_the_prefix() {
		assert_eq!(
			effective_program("pinentry-program-x /y\npinentry-timeout 5\n"),
			None
		);
	}
}
