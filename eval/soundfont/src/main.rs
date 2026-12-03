//! The eval SoundFont tool.
//!
//!     cargo run -p eval-soundfont -- build [--config chain.toml] [--out DIR] [--sources DIR] [--only ID]
//!     cargo run -p eval-soundfont -- render --soundfont piano.sf2 [--rate 44100] in.mid out.wav
//!
//! `build` cuts a piano out of each source bank in `manifest.toml` and writes
//! the MIDI generator's volume envelope into it. Without `--config` that is
//! `Envelope::default()`; with it, the `[spectrum_generator.envelope]` table of
//! a plugin config (what `eval --dump-config` prints). Sources are downloaded
//! to `--sources` (default `target/soundfont-sources`).

use std::path::{Path, PathBuf};

use eval_soundfont::envelope::Envelope;
use eval_soundfont::fetch;
use eval_soundfont::render::{self, SAMPLE_RATE};
use eval_soundfont::{Result, bail, cut};

fn main() {
	if let Err(e) = run() {
		eprintln!("error: {e}");
		std::process::exit(1);
	}
}

fn run() -> Result<()> {
	let mut args = std::env::args().skip(1);
	match args.next().as_deref() {
		Some("build") => build(args.collect()),
		Some("render") => render_command(args.collect()),
		_ => bail!("usage: eval-soundfont build|render ... (see the module docs in src/main.rs)"),
	}
}

/// `--flag value` pairs and positional arguments.
type Parsed = (Vec<(String, String)>, Vec<String>);

fn parse(args: Vec<String>, flags: &[&str]) -> Result<Parsed> {
	let (mut named, mut positional) = (Vec::new(), Vec::new());
	let mut args = args.into_iter();
	while let Some(arg) = args.next() {
		if flags.contains(&arg.as_str()) {
			let Some(value) = args.next() else {
				bail!("{arg} needs a value")
			};
			named.push((arg, value));
		} else if arg.starts_with("--") {
			bail!("unknown option {arg}");
		} else {
			positional.push(arg);
		}
	}
	Ok((named, positional))
}

fn flag<'a>(named: &'a [(String, String)], name: &str) -> Option<&'a str> {
	named
		.iter()
		.rev()
		.find(|(n, _)| n == name)
		.map(|(_, v)| v.as_str())
}

fn build(args: Vec<String>) -> Result<()> {
	let (named, _) = parse(args, &["--config", "--out", "--sources", "--only"])?;
	let envelope = match flag(&named, "--config") {
		Some(path) => envelope_from_config(Path::new(path))?,
		None => Envelope::default(),
	};
	let out = PathBuf::from(flag(&named, "--out").unwrap_or("."));
	let sources = flag(&named, "--sources")
		.map(PathBuf::from)
		.unwrap_or_else(fetch::default_sources);
	for path in cut::build_all(&envelope, &out, &sources, flag(&named, "--only"))? {
		println!("{}", path.display());
	}
	Ok(())
}

fn envelope_from_config(path: &Path) -> Result<Envelope> {
	let text = std::fs::read_to_string(path)?;
	let value: toml::Value = toml::from_str(&text)
		.map_err(|e| eval_soundfont::Error(format!("{}: {e}", path.display())))?;
	let Some(table) = value
		.get("spectrum_generator")
		.and_then(|t| t.get("envelope"))
	else {
		bail!("{}: no [spectrum_generator.envelope] table", path.display());
	};
	table
		.clone()
		.try_into()
		.map_err(|e| eval_soundfont::Error(format!("{}: {e}", path.display())))
}

fn render_command(args: Vec<String>) -> Result<()> {
	let (named, positional) = parse(args, &["--soundfont", "--rate"])?;
	let (Some(soundfont), [midi, wav]) = (flag(&named, "--soundfont"), positional.as_slice())
	else {
		bail!("usage: eval-soundfont render --soundfont piano.sf2 [--rate 44100] in.mid out.wav");
	};
	let rate = match flag(&named, "--rate") {
		Some(r) => r
			.parse()
			.map_err(|_| eval_soundfont::Error(format!("bad rate {r}")))?,
		None => SAMPLE_RATE,
	};
	let Some(fluidsynth) = render::find_fluidsynth() else {
		bail!("fluidsynth not found: install it or set $FLUIDSYNTH");
	};
	render::render(
		&fluidsynth,
		Path::new(soundfont),
		Path::new(midi),
		Path::new(wav),
		rate,
	)
}
