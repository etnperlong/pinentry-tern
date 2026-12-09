//! Keeps passphrases out of core dumps and away from same-user debuggers.

/// Disables core dumps and, on Linux, ptrace and `/proc/<pid>/mem` access
/// by other processes of this user. Best effort: failures are ignored.
pub fn harden() {
	let none = libc::rlimit {
		rlim_cur: 0,
		rlim_max: 0,
	};
	// SAFETY: setrlimit reads a valid rlimit.
	unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) };
	#[cfg(target_os = "linux")]
	// SAFETY: PR_SET_DUMPABLE takes plain integer arguments.
	unsafe {
		libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0)
	};
}
