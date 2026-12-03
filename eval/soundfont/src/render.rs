//! MIDI to WAV through FluidSynth. All eval audio comes from here.
//!
//! Reverb and chorus are off, so no note gets a tail the reference does not
//! know about. The sample rate is fixed (44100 unless asked otherwise), the
//! synth runs on one core with a fixed gain, and the output is 16-bit PCM, so
//! the same inputs give the same bytes from run to run. FluidSynth is found
//! through `$FLUIDSYNTH`, then the `PATH`; `$FLUIDSYNTH_LIB_DIR` is added to
//! the loader path for builds that are not installed.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{Result, bail};

pub const SAMPLE_RATE: u32 = 44_100;
const GAIN: &str = "0.5";

/// The `fluidsynth` executable, if there is one.
pub fn find_fluidsynth() -> Option<PathBuf> {
	if let Some(path) = std::env::var_os("FLUIDSYNTH") {
		return Some(path.into());
	}
	let path = std::env::var_os("PATH")?;
	std::env::split_paths(&path)
		.map(|dir| dir.join("fluidsynth"))
		.find(|candidate| candidate.is_file())
}

/// Renders `midi` with `soundfont` to a stereo 16-bit WAV at `rate`.
pub fn render(
	fluidsynth: &Path,
	soundfont: &Path,
	midi: &Path,
	wav: &Path,
	rate: u32,
) -> Result<()> {
	let raw = wav.with_extension("raw");
	let mut command = Command::new(fluidsynth);
	command
		.args(["-ni", "-q", "-r"])
		.arg(rate.to_string())
		.args(["-g", GAIN])
		.args(["-R", "0", "-C", "0"]) // reverb and chorus off
		.args(["-o", "synth.reverb.active=0"])
		.args(["-o", "synth.chorus.active=0"])
		.args(["-o", "synth.cpu-cores=1"])
		.args(["-o", "synth.polyphony=256"])
		.args(["-o", "synth.midi-bank-select=gm"])
		// Raw PCM, which every build can write; the WAV header is added
		// below, since a FluidSynth without libsndfile cannot write one.
		.args(["-T", "raw", "-O", "s16", "-E", "little", "-F"])
		.arg(&raw)
		.arg(soundfont)
		.arg(midi)
		.stdout(Stdio::null());
	if let Some(lib) = std::env::var_os("FLUIDSYNTH_LIB_DIR") {
		let mut paths = vec![PathBuf::from(lib)];
		if let Some(existing) = std::env::var_os("LD_LIBRARY_PATH") {
			paths.extend(std::env::split_paths(&existing));
		}
		command.env(
			"LD_LIBRARY_PATH",
			std::env::join_paths(paths).map_err(|e| crate::Error(e.to_string()))?,
		);
	}
	let status = command
		.status()
		.map_err(|e| crate::Error(format!("{}: {e}", fluidsynth.display())))?;
	if !status.success() {
		bail!("fluidsynth failed on {}: {status}", midi.display());
	}
	let pcm = std::fs::read(&raw)?;
	std::fs::remove_file(&raw)?;
	let spec = hound::WavSpec {
		channels: 2,
		sample_rate: rate,
		bits_per_sample: 16,
		sample_format: hound::SampleFormat::Int,
	};
	let mut out = hound::WavWriter::create(wav, spec).map_err(|e| crate::Error(e.to_string()))?;
	for pair in pcm.as_chunks::<2>().0 {
		out.write_sample(i16::from_le_bytes(*pair))
			.map_err(|e| crate::Error(e.to_string()))?;
	}
	out.finalize().map_err(|e| crate::Error(e.to_string()))?;
	Ok(())
}
