//! The source banks: the manifest that names them, and the download, unpack
//! and checksum of each.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{Result, bail};

/// `eval/soundfont/manifest.toml`, compiled in.
pub const MANIFEST: &str = include_str!("../manifest.toml");

#[derive(Debug, Deserialize)]
pub struct Manifest {
	pub source: Vec<Source>,
}

#[derive(Debug, Deserialize)]
pub struct Source {
	pub id: String,
	pub name: String,
	pub url: String,
	pub file: String,
	pub license: String,
	pub download_sha256: String,
	pub sha256: String,
	/// What the build produced when the manifest was last updated, for the
	/// build to warn when it differs. Not an error: floating-point libm differs
	/// between platforms, and the envelope test is the real check.
	pub derived_sha256: Option<String>,
	/// `deb` if the download is a Debian package holding the file at `member`.
	pub archive: Option<String>,
	pub member: Option<String>,
}

impl Manifest {
	pub fn load() -> Result<Manifest> {
		toml::from_str(MANIFEST).map_err(|e| crate::Error(format!("manifest.toml: {e}")))
	}
}

/// `<workspace>/target/soundfont-sources`, where downloads are kept.
pub fn default_sources() -> PathBuf {
	Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/soundfont-sources")
}

pub fn sha256(data: &[u8]) -> String {
	format!("{:x}", Sha256::digest(data))
}

fn sha256_file(path: &Path) -> Result<String> {
	Ok(sha256(&std::fs::read(path)?))
}

/// Downloads and unpacks a source's SF2 into `directory`, verifying both
/// checksums. A file already there with the right checksum is reused.
pub fn fetch(source: &Source, directory: &Path) -> Result<PathBuf> {
	std::fs::create_dir_all(directory)?;
	let sf2_path = directory.join(&source.file);
	if sf2_path.exists() && sha256_file(&sf2_path)? == source.sha256 {
		return Ok(sf2_path);
	}
	let archive = directory.join(format!("{}.download", source.id));
	if !archive.exists() || sha256_file(&archive)? != source.download_sha256 {
		eprintln!("downloading {}", source.url);
		let mut body = Vec::new();
		let response = ureq::get(&source.url)
			.call()
			.map_err(|e| crate::Error(format!("{}: {e}", source.url)))?;
		response
			.into_body()
			.with_config()
			.limit(1 << 30)
			.reader()
			.read_to_end(&mut body)?;
		// Written beside the destination, then renamed, so an interrupted
		// download is never mistaken for a whole one.
		let partial = archive.with_extension("partial");
		std::fs::write(&partial, &body)?;
		std::fs::rename(&partial, &archive)?;
	}
	if sha256_file(&archive)? != source.download_sha256 {
		bail!(
			"{}: download checksum differs from the manifest",
			source.url
		);
	}
	match source.archive.as_deref() {
		Some("deb") => {
			let Some(member) = &source.member else {
				bail!("source {} is a deb but names no member", source.id)
			};
			std::fs::write(&sf2_path, unpack_deb(&std::fs::read(&archive)?, member)?)?;
		}
		None => std::fs::rename(&archive, &sf2_path)?,
		Some(other) => bail!("unknown archive kind {other}"),
	}
	if sha256_file(&sf2_path)? != source.sha256 {
		bail!("{}: checksum differs from the manifest", sf2_path.display());
	}
	Ok(sf2_path)
}

/// Pulls one file out of a .deb (an `ar` archive holding `data.tar.xz`).
fn unpack_deb(deb: &[u8], member: &str) -> Result<Vec<u8>> {
	if !deb.starts_with(b"!<arch>\n") {
		bail!("not a Debian package");
	}
	let mut pos = 8;
	while pos + 60 <= deb.len() {
		let name = String::from_utf8_lossy(&deb[pos..pos + 16])
			.trim()
			.to_string();
		let size: usize = String::from_utf8_lossy(&deb[pos + 48..pos + 58])
			.trim()
			.parse()
			.map_err(|_| crate::Error("bad ar header".into()))?;
		let body = pos + 60;
		if body + size > deb.len() {
			bail!("ar member {name} runs past the end of the package");
		}
		if name.starts_with("data.tar") {
			let data = &deb[body..body + size];
			let tar = if name.ends_with(".xz") {
				let mut out = Vec::new();
				lzma_rs::xz_decompress(&mut std::io::Cursor::new(data), &mut out)
					.map_err(|e| crate::Error(format!("{name}: {e}")))?;
				out
			} else if name == "data.tar" {
				data.to_vec()
			} else {
				bail!("unsupported package compression {name}");
			};
			return extract(&tar, member);
		}
		pos = body + size + (size & 1);
	}
	bail!("no data.tar in the package")
}

fn extract(tar: &[u8], member: &str) -> Result<Vec<u8>> {
	let want = member.trim_start_matches("./");
	for entry in tar::Archive::new(tar).entries()? {
		let mut entry = entry?;
		if entry.path()?.to_string_lossy().trim_start_matches("./") == want {
			let mut out = Vec::new();
			entry.read_to_end(&mut out)?;
			return Ok(out);
		}
	}
	bail!("{member} is not in the package")
}
