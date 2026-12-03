//! The eval SoundFonts, built by this crate's build script from the sources in
//! `eval/soundfont/manifest.toml` and the MIDI generator's `Envelope`.

use std::path::PathBuf;

/// The SoundFont `id` from the manifest (`generaluser`, `fluidr3`), if the
/// build script managed to produce it. It does not when the sources cannot be
/// downloaded, which is a warning of the build, not an error.
pub fn path(id: &str) -> Option<PathBuf> {
	let path = PathBuf::from(option_env!("EVAL_SOUNDFONT_DIR")?).join(format!("{id}.sf2"));
	path.is_file().then_some(path)
}
