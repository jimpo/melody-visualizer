//! A small SoundFont 2 reader and writer: just enough to cut one preset out of a
//! bank and rewrite its generators.
//!
//! Generators are kept as `(operator, amount)` pairs, where the amount is the
//! raw 16 bits (a range generator packs its low and high bytes).

use std::path::Path;

use crate::{Result, bail};

// Generator operators used here (SoundFont 2.04 spec, section 8.1.3).
pub const GEN_START_ADDRS_OFFSET: u16 = 0;
pub const GEN_END_ADDRS_OFFSET: u16 = 1;
pub const GEN_STARTLOOP_ADDRS_OFFSET: u16 = 2;
pub const GEN_ENDLOOP_ADDRS_OFFSET: u16 = 3;
pub const GEN_START_ADDRS_COARSE_OFFSET: u16 = 4;
pub const GEN_END_ADDRS_COARSE_OFFSET: u16 = 12;
pub const GEN_STARTLOOP_ADDRS_COARSE_OFFSET: u16 = 45;
pub const GEN_ENDLOOP_ADDRS_COARSE_OFFSET: u16 = 50;
pub const GEN_DELAY_VOL_ENV: u16 = 33;
pub const GEN_ATTACK_VOL_ENV: u16 = 34;
pub const GEN_HOLD_VOL_ENV: u16 = 35;
pub const GEN_DECAY_VOL_ENV: u16 = 36;
pub const GEN_SUSTAIN_VOL_ENV: u16 = 37;
pub const GEN_RELEASE_VOL_ENV: u16 = 38;
pub const GEN_KEYTOVOLENVHOLD: u16 = 39;
pub const GEN_KEYTOVOLENVDECAY: u16 = 40;
pub const GEN_INSTRUMENT: u16 = 41;
pub const GEN_SAMPLE_ID: u16 = 53;
pub const GEN_SAMPLE_MODES: u16 = 54;
pub const GEN_OVERRIDING_ROOT_KEY: u16 = 58;

/// A generator amount as the signed 16-bit number it is for most operators.
pub fn signed(amount: u16) -> i32 {
	i32::from(amount as i16)
}

/// A preset or instrument zone: generators, and the raw 10-byte modulators.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Zone {
	pub gens: Vec<(u16, u16)>,
	pub mods: Vec<[u8; 10]>,
}

impl Zone {
	pub fn get(&self, oper: u16) -> Option<u16> {
		self.gens.iter().find(|g| g.0 == oper).map(|g| g.1)
	}

	/// Sets a generator, keeping `instrument` and `sampleID` last, where the
	/// format wants them.
	pub fn set(&mut self, oper: u16, amount: u16) {
		if let Some(g) = self.gens.iter_mut().find(|g| g.0 == oper) {
			g.1 = amount;
			return;
		}
		let at = match self.gens.last() {
			Some(&(o, _)) if o == GEN_INSTRUMENT || o == GEN_SAMPLE_ID => self.gens.len() - 1,
			_ => self.gens.len(),
		};
		self.gens.insert(at, (oper, amount));
	}

	pub fn remove(&mut self, oper: u16) {
		self.gens.retain(|g| g.0 != oper);
	}
}

#[derive(Debug, Clone)]
pub struct Preset {
	pub name: String,
	pub program: u16,
	pub bank: u16,
	pub zones: Vec<Zone>,
}

#[derive(Debug, Clone)]
pub struct Instrument {
	pub name: String,
	pub zones: Vec<Zone>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
	pub name: String,
	pub start: u32,
	pub end: u32,
	pub loop_start: u32,
	pub loop_end: u32,
	pub rate: u32,
	pub pitch: u8,
	pub correction: i8,
	pub link: u16,
	pub kind: u16,
}

#[derive(Debug, Clone)]
pub struct SoundFont {
	/// The INFO chunks, in order: fourcc and body.
	pub info: Vec<([u8; 4], Vec<u8>)>,
	/// 16-bit samples, little-endian.
	pub smpl: Vec<u8>,
	pub sm24: Option<Vec<u8>>,
	pub presets: Vec<Preset>,
	pub instruments: Vec<Instrument>,
	pub samples: Vec<Sample>,
}

const PHDR: usize = 38;
const SHDR: usize = 46;
const MOD: usize = 10;

fn u16_at(d: &[u8], at: usize) -> u16 {
	u16::from_le_bytes([d[at], d[at + 1]])
}

fn u32_at(d: &[u8], at: usize) -> u32 {
	u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]])
}

/// The chunks of `data[pos..end]`: tag, body start and body size.
fn chunks(data: &[u8], mut pos: usize, end: usize) -> Result<Vec<([u8; 4], usize, usize)>> {
	let mut out = Vec::new();
	while pos + 8 <= end {
		let tag = [data[pos], data[pos + 1], data[pos + 2], data[pos + 3]];
		let size = u32_at(data, pos + 4) as usize;
		if pos + 8 + size > data.len() {
			bail!(
				"chunk {} runs past the end of the file",
				String::from_utf8_lossy(&tag)
			);
		}
		out.push((tag, pos + 8, size));
		pos += 8 + size + (size & 1);
	}
	Ok(out)
}

fn name(raw: &[u8]) -> String {
	let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
	raw[..end].iter().map(|&b| b as char).collect()
}

/// Splits `body` into records of `size` bytes, ignoring a trailing partial one.
fn records(body: &[u8], size: usize) -> impl Iterator<Item = &[u8]> {
	body.chunks_exact(size)
}

fn zones(
	bag: &[(usize, usize)],
	gens: &[(u16, u16)],
	mods: &[[u8; 10]],
	first: usize,
	last: usize,
) -> Result<Vec<Zone>> {
	let mut out = Vec::new();
	for b in first..last {
		let (Some(&(g0, m0)), Some(&(g1, m1))) = (bag.get(b), bag.get(b + 1)) else {
			bail!("zone {b} is past the bag list");
		};
		if g1 > gens.len() || g0 > g1 || m1 > mods.len() || m0 > m1 {
			bail!("zone {b} indexes outside the generator or modulator list");
		}
		out.push(Zone {
			gens: gens[g0..g1].to_vec(),
			mods: mods[m0..m1].to_vec(),
		});
	}
	Ok(out)
}

pub fn read(path: &Path) -> Result<SoundFont> {
	parse(&std::fs::read(path)?)
}

pub fn parse(data: &[u8]) -> Result<SoundFont> {
	if data.len() < 12 || &data[..4] != b"RIFF" || &data[8..12] != b"sfbk" {
		bail!("not a SoundFont 2 file");
	}
	let mut info = Vec::new();
	let mut smpl = Vec::new();
	let mut sm24 = None;
	let mut pdta: Vec<([u8; 4], &[u8])> = Vec::new();
	for (tag, pos, size) in chunks(data, 12, data.len())? {
		if &tag != b"LIST" || size < 4 {
			continue;
		}
		let kind = &data[pos..pos + 4];
		for (sub, spos, ssize) in chunks(data, pos + 4, pos + size)? {
			let body = &data[spos..spos + ssize];
			match kind {
				b"INFO" => info.push((sub, body.to_vec())),
				b"sdta" if &sub == b"smpl" => smpl = body.to_vec(),
				b"sdta" if &sub == b"sm24" => sm24 = Some(body.to_vec()),
				b"pdta" => pdta.push((sub, body)),
				_ => {}
			}
		}
	}
	let find = |key: &[u8; 4]| -> Result<&[u8]> {
		match pdta.iter().find(|(tag, _)| tag == key) {
			Some(&(_, body)) => Ok(body),
			None => bail!("no {} chunk", String::from_utf8_lossy(key)),
		}
	};
	let bags = |body: &[u8]| -> Vec<(usize, usize)> {
		records(body, 4)
			.map(|r| (usize::from(u16_at(r, 0)), usize::from(u16_at(r, 2))))
			.collect()
	};
	let gens = |body: &[u8]| -> Vec<(u16, u16)> {
		records(body, 4)
			.map(|r| (u16_at(r, 0), u16_at(r, 2)))
			.collect()
	};
	let mods = |body: &[u8]| -> Vec<[u8; 10]> {
		records(body, MOD).map(|r| r.try_into().unwrap()).collect()
	};

	let phdr: Vec<&[u8]> = records(find(b"phdr")?, PHDR).collect();
	let pbag = bags(find(b"pbag")?);
	let pgen = gens(find(b"pgen")?);
	let pmod = mods(find(b"pmod")?);
	let inst: Vec<&[u8]> = records(find(b"inst")?, 22).collect();
	let ibag = bags(find(b"ibag")?);
	let igen = gens(find(b"igen")?);
	let imod = mods(find(b"imod")?);
	let shdr: Vec<&[u8]> = records(find(b"shdr")?, SHDR).collect();

	let mut presets = Vec::new();
	for pair in phdr.windows(2) {
		let (h, next) = (pair[0], pair[1]);
		let (bag0, bag1) = (usize::from(u16_at(h, 24)), usize::from(u16_at(next, 24)));
		presets.push(Preset {
			name: name(&h[..20]),
			program: u16_at(h, 20),
			bank: u16_at(h, 22),
			zones: zones(&pbag, &pgen, &pmod, bag0, bag1)?,
		});
	}
	let mut instruments = Vec::new();
	for pair in inst.windows(2) {
		let (bag0, bag1) = (
			usize::from(u16_at(pair[0], 20)),
			usize::from(u16_at(pair[1], 20)),
		);
		instruments.push(Instrument {
			name: name(&pair[0][..20]),
			zones: zones(&ibag, &igen, &imod, bag0, bag1)?,
		});
	}
	let samples = shdr[..shdr.len().saturating_sub(1)]
		.iter()
		.map(|s| Sample {
			name: name(&s[..20]),
			start: u32_at(s, 20),
			end: u32_at(s, 24),
			loop_start: u32_at(s, 28),
			loop_end: u32_at(s, 32),
			rate: u32_at(s, 36),
			pitch: s[40],
			correction: s[41] as i8,
			link: u16_at(s, 42),
			kind: u16_at(s, 44),
		})
		.collect();
	Ok(SoundFont {
		info,
		smpl,
		sm24,
		presets,
		instruments,
		samples,
	})
}

fn chunk(tag: &[u8], body: &[u8]) -> Vec<u8> {
	let mut out = tag.to_vec();
	out.extend((body.len() as u32).to_le_bytes());
	out.extend(body);
	if body.len() & 1 == 1 {
		out.push(0);
	}
	out
}

fn list(kind: &[u8], chunks: &[Vec<u8>]) -> Vec<u8> {
	let mut body = kind.to_vec();
	for c in chunks {
		body.extend(c);
	}
	chunk(b"LIST", &body)
}

fn padname(name: &str) -> [u8; 20] {
	let mut out = [0u8; 20];
	for (o, c) in out.iter_mut().zip(name.chars().take(19)) {
		*o = u8::try_from(u32::from(c)).unwrap_or(b'?');
	}
	out
}

fn phdr(name: &str, program: u16, bank: u16, bag: usize) -> Vec<u8> {
	let mut r = padname(name).to_vec();
	r.extend(program.to_le_bytes());
	r.extend(bank.to_le_bytes());
	r.extend((bag as u16).to_le_bytes());
	r.extend([0u8; 12]); // library, genre, morphology
	r
}

/// The bags, generators and modulators of `zones`, appended to the lists, with
/// the terminal records the format requires after them.
struct Lists {
	bag: Vec<u8>,
	gen_count: usize,
	gens: Vec<u8>,
	mod_count: usize,
	mods: Vec<u8>,
	bags: usize,
}

impl Lists {
	fn new() -> Self {
		Lists {
			bag: Vec::new(),
			gen_count: 0,
			gens: Vec::new(),
			mod_count: 0,
			mods: Vec::new(),
			bags: 0,
		}
	}

	fn add(&mut self, zones: &[Zone]) {
		for z in zones {
			self.bag.extend((self.gen_count as u16).to_le_bytes());
			self.bag.extend((self.mod_count as u16).to_le_bytes());
			self.bags += 1;
			for &(o, a) in &z.gens {
				self.gens.extend(o.to_le_bytes());
				self.gens.extend(a.to_le_bytes());
				self.gen_count += 1;
			}
			for m in &z.mods {
				self.mods.extend(m);
				self.mod_count += 1;
			}
		}
	}

	fn finish(&mut self) {
		self.bag.extend((self.gen_count as u16).to_le_bytes());
		self.bag.extend((self.mod_count as u16).to_le_bytes());
		self.gens.extend([0u8; 4]);
		self.mods.extend([0u8; MOD]);
	}
}

pub fn write(sf: &SoundFont, path: &Path) -> Result<()> {
	std::fs::write(path, serialize(sf))?;
	Ok(())
}

pub fn serialize(sf: &SoundFont) -> Vec<u8> {
	let mut p = Lists::new();
	let mut phdrs = Vec::new();
	for preset in &sf.presets {
		phdrs.extend(phdr(&preset.name, preset.program, preset.bank, p.bags));
		p.add(&preset.zones);
	}
	phdrs.extend(phdr("EOP", 0, 0, p.bags));
	p.finish();

	let mut i = Lists::new();
	let mut insts = Vec::new();
	for inst in &sf.instruments {
		insts.extend(padname(&inst.name));
		insts.extend((i.bags as u16).to_le_bytes());
		i.add(&inst.zones);
	}
	insts.extend(padname("EOI"));
	insts.extend((i.bags as u16).to_le_bytes());
	i.finish();

	let mut shdrs = Vec::new();
	let mut sample = |name: &str, s: [u32; 5], pitch: u8, correction: i8, link: u16, kind: u16| {
		shdrs.extend(padname(name));
		for v in s {
			shdrs.extend(v.to_le_bytes());
		}
		shdrs.push(pitch);
		shdrs.push(correction as u8);
		shdrs.extend(link.to_le_bytes());
		shdrs.extend(kind.to_le_bytes());
	};
	for s in &sf.samples {
		sample(
			&s.name,
			[s.start, s.end, s.loop_start, s.loop_end, s.rate],
			s.pitch,
			s.correction,
			s.link,
			s.kind,
		);
	}
	sample("EOS", [0; 5], 0, 0, 0, 0);

	let info: Vec<Vec<u8>> = sf.info.iter().map(|(tag, body)| chunk(tag, body)).collect();
	let mut sdta = vec![chunk(b"smpl", &sf.smpl)];
	if let Some(sm24) = &sf.sm24 {
		sdta.push(chunk(b"sm24", sm24));
	}
	let pdta = [
		chunk(b"phdr", &phdrs),
		chunk(b"pbag", &p.bag),
		chunk(b"pmod", &p.mods),
		chunk(b"pgen", &p.gens),
		chunk(b"inst", &insts),
		chunk(b"ibag", &i.bag),
		chunk(b"imod", &i.mods),
		chunk(b"igen", &i.gens),
		chunk(b"shdr", &shdrs),
	];
	let mut body = b"sfbk".to_vec();
	body.extend(list(b"INFO", &info));
	body.extend(list(b"sdta", &sdta));
	body.extend(list(b"pdta", &pdta));
	let mut out = b"RIFF".to_vec();
	out.extend((body.len() as u32).to_le_bytes());
	out.extend(body);
	out
}
