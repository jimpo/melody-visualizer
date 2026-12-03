//! Cuts one piano out of a source bank and writes a volume envelope into it.
//!
//! * Each sample is replaced by a stationary loop of the same harmonic content:
//!   the recorded loop is analysed, and a whole number of periods of its
//!   harmonics is resynthesised at exactly the key's pitch. A recorded loop is
//!   not periodic, so it beats and glitches at the wrap, and a recorded decay
//!   would multiply the envelope; the loop has neither, so the envelope alone
//!   shapes the sound.
//! * Every preset-level generator, modulator, filter, LFO, modulation
//!   envelope, reverb/chorus send and key-scaling generator is removed.
//! * The volume envelope is set to the given values, in timecents and
//!   centibels.
//!
//! The output is deterministic: the same source and envelope give the same
//! bytes.

use std::f64::consts::TAU;
use std::path::{Path, PathBuf};

use crate::envelope::Envelope;
use crate::fetch::{Manifest, fetch, sha256};
use crate::sf2::{self, Instrument, Preset, Sample, SoundFont, Zone};
use crate::{Result, bail};

/// The SoundFont minimum: about a millisecond.
const FLOOR_TIMECENTS: i32 = -12000;
/// Points the format requires after each sample.
const EXTRA_SAMPLE_POINTS: usize = 46;
/// About how long a loop is, in samples.
const LOOP_SAMPLES: f64 = 4096.0;

/// Generators that would colour the sound or its level beyond the envelope.
fn stripped(oper: u16) -> bool {
	use sf2::*;
	matches!(
		oper,
		GEN_START_ADDRS_OFFSET
			| GEN_END_ADDRS_OFFSET
			| GEN_START_ADDRS_COARSE_OFFSET
			| GEN_END_ADDRS_COARSE_OFFSET
			| 5..=11 // LFO and mod envelope routings, filter
			| 13
			| 15 | 16 // chorus and reverb sends
			| 17 // pan: every voice plays centred
			| 21..=32 // LFO and modulation envelope timing
			| GEN_DELAY_VOL_ENV
			| GEN_ATTACK_VOL_ENV
			| GEN_HOLD_VOL_ENV
			| GEN_DECAY_VOL_ENV
			| GEN_SUSTAIN_VOL_ENV
			| GEN_RELEASE_VOL_ENV
			| GEN_KEYTOVOLENVHOLD
			| GEN_KEYTOVOLENVDECAY
			| 46 | 47 // forced key and velocity
			| 51 | 52 // tuning offsets: every key plays at its own pitch
			| 57 // exclusive class
	)
}

fn timecents(seconds: f64) -> i32 {
	if seconds <= 0.0 {
		FLOOR_TIMECENTS
	} else {
		FLOOR_TIMECENTS.max((1200.0 * seconds.log2()).round_ties_even() as i32)
	}
}

/// The volume envelope as SoundFont generators: (operator, amount).
pub fn envelope_generators(env: &Envelope) -> Vec<(u16, u16)> {
	let amount = |v: i32| v as u16;
	vec![
		(sf2::GEN_DELAY_VOL_ENV, amount(timecents(env.delay))),
		(sf2::GEN_ATTACK_VOL_ENV, amount(timecents(env.attack))),
		(sf2::GEN_HOLD_VOL_ENV, amount(timecents(env.hold))),
		(sf2::GEN_DECAY_VOL_ENV, amount(timecents(env.decay))),
		(
			sf2::GEN_SUSTAIN_VOL_ENV,
			amount((env.sustain * 10.0).round_ties_even() as i32),
		),
		(sf2::GEN_RELEASE_VOL_ENV, amount(timecents(env.release))),
		(
			sf2::GEN_KEYTOVOLENVHOLD,
			amount(env.key_to_hold.round_ties_even() as i32),
		),
		(
			sf2::GEN_KEYTOVOLENVDECAY,
			amount(env.key_to_decay.round_ties_even() as i32),
		),
	]
}

/// A zero-terminated string padded to an even length, as FluidSynth insists.
fn text(string: &str) -> Vec<u8> {
	let mut raw: Vec<u8> = string
		.chars()
		.map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
		.collect();
	raw.push(0);
	if raw.len() & 1 == 1 {
		raw.push(0);
	}
	raw
}

/// `Σ w·x·e^(-2πi·cycles·n)`, for a window `wx` already multiplied out.
///
/// Rotates a phasor instead of calling `sin`/`cos` per point, and restarts it
/// from the exact value now and then so the rounding does not accumulate.
fn project(wx: &[f64], cycles: f64) -> (f64, f64) {
	const RESYNC: usize = 512;
	let (mut re, mut im) = (0.0, 0.0);
	let step = (f64::cos(-TAU * cycles), f64::sin(-TAU * cycles));
	for (block, chunk) in wx.chunks(RESYNC).enumerate() {
		let phase = -TAU * cycles * (block * RESYNC) as f64;
		let mut p = (phase.cos(), phase.sin());
		for &v in chunk {
			re += v * p.0;
			im += v * p.1;
			p = (p.0 * step.0 - p.1 * step.1, p.0 * step.1 + p.1 * step.0);
		}
	}
	(re, im)
}

fn hanning(n: usize) -> Vec<f64> {
	if n == 1 {
		return vec![1.0];
	}
	(0..n)
		.map(|i| 0.5 - 0.5 * (TAU * i as f64 / (n - 1) as f64).cos())
		.collect()
}

fn windowed(x: &[f64], len: usize) -> (Vec<f64>, Vec<f64>) {
	let x = &x[..x.len().min(len)];
	let mean = x.iter().sum::<f64>() / x.len() as f64;
	let w = hanning(x.len());
	let wx = x.iter().zip(&w).map(|(v, w)| (v - mean) * w).collect();
	(wx, w)
}

/// The fundamental of a roughly periodic signal near `nominal` Hz: the
/// frequency within a semitone whose first harmonics carry the most power.
fn estimate_f0(x: &[f64], rate: f64, nominal: f64) -> f64 {
	let (wx, _) = windowed(x, 32768);
	let power = |f: f64| -> f64 {
		(1..=6)
			.map(|h| {
				let (re, im) = project(&wx, f64::from(h) * f / rate);
				re * re + im * im
			})
			.sum()
	};
	let at = |cents: f64| nominal * (cents / 1200.0).exp2();
	let mut best = (f64::NEG_INFINITY, 0.0);
	for i in 0..=100 {
		let cents = -100.0 + 2.0 * f64::from(i);
		let p = power(at(cents));
		if p > best.0 {
			best = (p, cents);
		}
	}
	let centre = best.1;
	let mut best = (f64::NEG_INFINITY, 0.0);
	for i in 0..=40 {
		let f = at(centre - 2.0 + 0.1 * f64::from(i));
		let p = power(f);
		if p > best.0 {
			best = (p, f);
		}
	}
	best.1
}

/// A stationary loop for `sample`: its samples, loop length and rate.
///
/// The loop is `k` periods of the recorded loop's own harmonics, at the phases
/// and amplitudes it measured, and the rate is chosen so that it plays at
/// exactly `root_key`'s pitch.
fn loopify(font: &SoundFont, sample: &Sample, root_key: u8) -> Result<(Vec<i16>, usize, u32)> {
	let rate = f64::from(sample.rate);
	let (from, to) = (sample.loop_start as usize * 2, sample.loop_end as usize * 2);
	if to > font.smpl.len() {
		bail!("sample {}: loop is outside the sample data", sample.name);
	}
	let x: Vec<f64> = font.smpl[from..to]
		.as_chunks::<2>()
		.0
		.iter()
		.map(|b| f64::from(i16::from_le_bytes(*b)))
		.collect();
	let root_freq = 440.0 * ((f64::from(root_key) - 69.0) / 12.0).exp2();
	// The sample's own pitch is the root's less its correction.
	let nominal = root_freq * (-f64::from(sample.correction) / 1200.0).exp2();
	let f0 = estimate_f0(&x, rate, nominal);
	let period = rate / f0;
	if (x.len() as f64) < 4.0 * period {
		bail!("sample {}: loop shorter than four periods", sample.name);
	}
	let (wx, w) = windowed(&x, 65536);
	let w_sum: f64 = w.iter().sum();
	let harmonics = (0.45 * rate / f0) as usize;
	let coeffs: Vec<(f64, f64)> = (1..=harmonics)
		.map(|h| {
			let (re, im) = project(&wx, h as f64 * f0 / rate);
			// `wx` is mean-free, so this is the harmonic's amplitude and phase.
			(2.0 * re / w_sum, 2.0 * im / w_sum)
		})
		.collect();
	let periods = ((LOOP_SAMPLES / period).floor() as usize).max(1);
	let length = (periods as f64 * period).round_ties_even() as usize;
	let new_rate = (root_freq * length as f64 / periods as f64).round_ties_even() as u32;
	let mut y = vec![0.0f64; length];
	for (h, &(re, im)) in coeffs.iter().enumerate() {
		// The harmonic is Re(c · e^(iθ)) for the complex amplitude c measured.
		let cycles = (h + 1) as f64 * periods as f64 / length as f64;
		for (t, out) in y.iter_mut().enumerate() {
			let theta = TAU * cycles * t as f64;
			*out += re * theta.cos() - im * theta.sin();
		}
	}
	// Keep the recorded loop's loudness.
	let recorded = wx.len().min(65536);
	let window = &x[..recorded];
	let mean = window.iter().sum::<f64>() / recorded as f64;
	let want = window.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / recorded as f64;
	let have = y.iter().map(|v| v * v).sum::<f64>() / length as f64;
	if have > 0.0 {
		let gain = (want / have).sqrt();
		y.iter_mut().for_each(|v| *v *= gain);
	}
	let peak = y.iter().fold(0.0f64, |m, v| m.max(v.abs()));
	if peak > 32767.0 {
		let gain = 32767.0 / peak;
		y.iter_mut().for_each(|v| *v *= gain);
	}
	let pcm = y
		.iter()
		.map(|v| v.round_ties_even().clamp(-32768.0, 32767.0) as i16)
		.collect();
	Ok((pcm, length, new_rate))
}

/// Cut state: the samples written so far.
struct Samples<'a> {
	font: &'a SoundFont,
	roots: &'a [(usize, u8)],
	out: Vec<Sample>,
	smpl: Vec<u8>,
	index_of: Vec<(usize, usize)>,
}

impl Samples<'_> {
	fn index(&mut self, old: usize) -> Result<usize> {
		if let Some(&(_, new)) = self.index_of.iter().find(|(o, _)| *o == old) {
			return Ok(new);
		}
		let s = &self.font.samples[old];
		if s.kind & 0x8000 != 0 {
			bail!("sample {} is in ROM", s.name);
		}
		if s.loop_end <= s.loop_start {
			bail!("sample {} has no loop", s.name);
		}
		let root = self
			.roots
			.iter()
			.find(|(o, _)| *o == old)
			.map(|r| r.1)
			.unwrap_or(60);
		let (pcm, length, rate) = loopify(self.font, s, root)?;
		let start = (self.smpl.len() / 2) as u32;
		for v in &pcm {
			self.smpl.extend(v.to_le_bytes());
		}
		// Points past the end for the interpolator: the loop's start again.
		for i in 0..EXTRA_SAMPLE_POINTS {
			self.smpl.extend(pcm[i % pcm.len()].to_le_bytes());
		}
		let new = self.out.len();
		self.out.push(Sample {
			name: s.name.clone(),
			start,
			end: start + length as u32,
			loop_start: start,
			loop_end: start + length as u32,
			rate,
			pitch: root,
			correction: 0,
			link: 0,
			kind: 1,
		});
		self.index_of.push((old, new));
		Ok(new)
	}
}

fn find_preset(font: &SoundFont, bank: u16, program: u16) -> Result<&Preset> {
	match font
		.presets
		.iter()
		.find(|p| p.bank == bank && p.program == program)
	{
		Some(p) => Ok(p),
		None => bail!("no preset {bank}:{program}"),
	}
}

/// One instrument out of the font's grand piano (preset 0:0): its first layer,
/// with the samples replaced by loops and the envelope replaced.
pub fn cut(
	font: &SoundFont,
	envelope: &[(u16, u16)],
	name: &str,
	comment: &str,
) -> Result<SoundFont> {
	let preset = find_preset(font, 0, 0)?;
	let Some(layer) = preset
		.zones
		.iter()
		.find(|z| z.get(sf2::GEN_INSTRUMENT).is_some())
	else {
		bail!("preset 0:0 has no instrument");
	};
	let Some(source) = font
		.instruments
		.get(usize::from(layer.get(sf2::GEN_INSTRUMENT).unwrap()))
	else {
		bail!("preset 0:0 names an instrument that does not exist");
	};

	let mut roots: Vec<(usize, u8)> = Vec::new();
	for z in &source.zones {
		let Some(old) = z.get(sf2::GEN_SAMPLE_ID) else {
			continue;
		};
		let old = usize::from(old);
		let Some(s) = font.samples.get(old) else {
			bail!("zone names sample {old}, which does not exist")
		};
		let override_key = z
			.get(sf2::GEN_OVERRIDING_ROOT_KEY)
			.map(sf2::signed)
			.filter(|&k| k >= 0);
		let root = override_key.unwrap_or(i32::from(s.pitch));
		if !roots.iter().any(|(o, _)| *o == old) {
			roots.push((old, if root < 128 { root as u8 } else { 60 }));
		}
	}

	let mut samples = Samples {
		font,
		roots: &roots,
		out: Vec::new(),
		smpl: Vec::new(),
		index_of: Vec::new(),
	};
	let mut zones = Vec::new();
	for z in &source.zones {
		let old = z.get(sf2::GEN_SAMPLE_ID).map(usize::from);
		// A stereo pair's two recordings sum with a phase that a fraction of a
		// cent of detune walks around, so only the left one is kept.
		if let Some(old) = old
			&& font.samples[old].kind & 2 != 0
		{
			continue;
		}
		// No modulators: the SoundFont defaults apply.
		let mut zone = Zone {
			gens: z.gens.iter().copied().filter(|g| !stripped(g.0)).collect(),
			mods: Vec::new(),
		};
		for oper in [
			sf2::GEN_SAMPLE_ID,
			sf2::GEN_STARTLOOP_ADDRS_OFFSET,
			sf2::GEN_ENDLOOP_ADDRS_OFFSET,
			sf2::GEN_STARTLOOP_ADDRS_COARSE_OFFSET,
			sf2::GEN_ENDLOOP_ADDRS_COARSE_OFFSET,
			sf2::GEN_SAMPLE_MODES,
		] {
			zone.remove(oper);
		}
		match old {
			None => {
				zone.gens.extend_from_slice(envelope);
				zone.set(sf2::GEN_SAMPLE_MODES, 1);
			}
			Some(old) => {
				zone.set(sf2::GEN_SAMPLE_MODES, 1);
				zone.gens
					.push((sf2::GEN_SAMPLE_ID, samples.index(old)? as u16));
			}
		}
		zones.push(zone);
	}
	// The global zone, if the source had none, carries the envelope.
	if zones
		.first()
		.is_some_and(|z| z.get(sf2::GEN_SAMPLE_ID).is_some())
	{
		zones.insert(
			0,
			Zone {
				gens: envelope.to_vec(),
				mods: Vec::new(),
			},
		);
	}
	// Sample links are dropped (the L/R pairs play as two mono voices).

	let info = vec![
		(*b"ifil", [2u16.to_le_bytes(), 1u16.to_le_bytes()].concat()),
		(*b"isng", b"EMU8000\0".to_vec()),
		(*b"INAM", text(name)),
		(*b"ICMT", text(comment)),
	];
	let short: String = name.chars().take(19).collect();
	Ok(SoundFont {
		info,
		smpl: samples.smpl,
		sm24: None,
		presets: vec![Preset {
			name: short.clone(),
			program: 0,
			bank: 0,
			zones: vec![Zone {
				gens: vec![(sf2::GEN_INSTRUMENT, 0)],
				mods: Vec::new(),
			}],
		}],
		instruments: vec![Instrument { name: short, zones }],
		samples: samples.out,
	})
}

/// Builds every source in the manifest (or just `only`) into `out`, from the
/// banks in `sources`, and returns the paths written.
pub fn build_all(
	envelope: &Envelope,
	out: &Path,
	sources: &Path,
	only: Option<&str>,
) -> Result<Vec<PathBuf>> {
	std::fs::create_dir_all(out)?;
	let generators = envelope_generators(envelope);
	let mut written = Vec::new();
	for source in Manifest::load()?.source {
		if only.is_some_and(|id| id != source.id) {
			continue;
		}
		let font = sf2::read(&fetch(&source, sources)?)?;
		let comment = format!(
			"Eval piano cut from {} ({}), {}",
			source.name, source.license, source.url
		);
		let built = cut(&font, &generators, &format!("Eval {}", source.id), &comment)?;
		let path = out.join(format!("{}.sf2", source.id));
		sf2::write(&built, &path)?;
		if let Some(expected) = &source.derived_sha256
			&& *expected != sha256(&std::fs::read(&path)?)
		{
			eprintln!(
				"warning: {} differs from the manifest's derived_sha256: expected if the envelope or the build changed (update the manifest), or the platform's libm differs",
				path.display()
			);
		}
		written.push(path);
	}
	Ok(written)
}
