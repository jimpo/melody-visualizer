//! Builds the eval SoundFonts into `OUT_DIR` from `Envelope::default()`.
//!
//! The sources are downloaded once to `target/soundfont-sources` (override with
//! `EVAL_SOUNDFONT_SOURCES`). `EVAL_SOUNDFONT_DIR` names a directory of
//! already-built SoundFonts to use instead, for machines that cannot download.
//! A failed build is a warning: the tests that need the SoundFonts then skip.

use std::path::PathBuf;

use eval_soundfont::envelope::Envelope;
use eval_soundfont::fetch;

fn main() {
	println!("cargo:rerun-if-changed=build.rs");
	println!("cargo:rerun-if-changed=../soundfont/manifest.toml");
	println!("cargo:rerun-if-changed=../soundfont/src");
	println!("cargo:rerun-if-env-changed=EVAL_SOUNDFONT_DIR");
	println!("cargo:rerun-if-env-changed=EVAL_SOUNDFONT_SOURCES");

	if let Some(dir) = std::env::var_os("EVAL_SOUNDFONT_DIR") {
		println!(
			"cargo:rustc-env=EVAL_SOUNDFONT_DIR={}",
			PathBuf::from(dir).display()
		);
		return;
	}
	let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("soundfonts");
	let sources = std::env::var_os("EVAL_SOUNDFONT_SOURCES")
		.map(PathBuf::from)
		.unwrap_or_else(fetch::default_sources);
	match eval_soundfont::cut::build_all(&Envelope::default(), &out, &sources, None) {
		Ok(_) => println!("cargo:rustc-env=EVAL_SOUNDFONT_DIR={}", out.display()),
		Err(e) => {
			println!("cargo:warning=eval SoundFonts not built, tests that need them will skip: {e}")
		}
	}
}
