//! The eval SoundFonts: the volume envelope they are written with, and, behind
//! the `build` feature, the tooling that cuts a piano out of a source bank,
//! writes the envelope into it, and renders MIDI through FluidSynth.

pub mod envelope;

#[cfg(feature = "build")]
pub mod cut;
#[cfg(feature = "build")]
pub mod fetch;
#[cfg(feature = "build")]
pub mod render;
#[cfg(feature = "build")]
pub mod sf2;

#[cfg(feature = "build")]
pub use error::{Error, Result};

#[cfg(feature = "build")]
mod error {
	use std::fmt;

	#[derive(Debug)]
	pub struct Error(pub String);

	pub type Result<T> = std::result::Result<T, Error>;

	impl fmt::Display for Error {
		fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
			f.write_str(&self.0)
		}
	}

	impl std::error::Error for Error {}

	impl From<std::io::Error> for Error {
		fn from(e: std::io::Error) -> Self {
			Error(e.to_string())
		}
	}
}

/// An error from a format string.
#[cfg(feature = "build")]
#[macro_export]
macro_rules! bail {
	($($arg:tt)*) => {
		return Err($crate::Error(format!($($arg)*)))
	};
}
