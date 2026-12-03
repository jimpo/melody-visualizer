//! The volume envelope the MIDI generator draws and the eval SoundFonts are cut
//! with. It lives here, not in the plugin, so that the build script that writes
//! the SoundFonts reads the very numbers the generator does.

/// The fade rate's reference: a SoundFont's decay and release times are how
/// long a fade from the peak to silence would take, and silence is 96 dB down.
/// The SoundFont spec leaves the range open; FluidSynth, which renders the eval
/// audio, uses 960 centibels (`FLUID_PEAK_ATTENUATION`), and the envelope test
/// in the plugin's `tests/soundfont_envelope.rs` holds the two together.
pub const FADE_DB: f64 = 96.0;

/// Below this fraction of the peak a fading note is gone.
pub fn silent(level: f64) -> bool {
	level <= db_to_amplitude(FADE_DB)
}

pub fn db_to_amplitude(db: f64) -> f64 {
	10f64.powf(-db / 20.0)
}

/// The key the key-scaling generators count from.
const MIDDLE_KEY: f64 = 60.0;

/// Seconds for a SoundFont time in timecents.
pub fn seconds(timecents: f64) -> f64 {
	(timecents / 1200.0).exp2()
}

/// The SoundFont 2 volume envelope: delay, attack, hold, decay, sustain, release.
///
/// Times are in seconds (a SoundFont's timecents through [`seconds`]) and the
/// sustain is in dB below the peak (its centibels over ten). The attack is a
/// straight line of amplitude; the decay and release fall at a fixed dB per
/// second, so `decay` and `release` are the time a fade from the peak all the
/// way to silence would take.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Envelope {
	/// Silence before the attack starts.
	pub delay: f64,
	/// From silence to the peak.
	pub attack: f64,
	/// At the peak.
	pub hold: f64,
	/// The time a fade from the peak to silence takes; the note falls at that
	/// rate until it reaches the sustain level.
	pub decay: f64,
	/// The level held while the key is, in dB below the peak.
	pub sustain: f64,
	/// The time a fade from the peak to silence takes once the key is let go.
	pub release: f64,
	/// Timecents the hold shortens by per key above middle C
	/// (`GEN_KEYTOVOLENVHOLD`).
	pub key_to_hold: f64,
	/// The same for the decay (`GEN_KEYTOVOLENVDECAY`).
	pub key_to_decay: f64,
}

impl Default for Envelope {
	fn default() -> Self {
		Envelope {
			delay: 0.0,
			attack: 0.005,
			hold: 0.0,
			decay: 5.0,
			sustain: 6.0,
			release: 1.0,
			key_to_hold: 0.0,
			key_to_decay: 0.0,
		}
	}
}

impl Envelope {
	/// A time scaled by the key, `timecents` per key above middle C.
	fn keyed(seconds_at_middle: f64, timecents: f64, key: u8) -> f64 {
		seconds_at_middle * seconds(timecents * (MIDDLE_KEY - f64::from(key)))
	}

	/// The level of a key held for `age` seconds, as a fraction of the peak.
	pub fn held(&self, age: f64, key: u8) -> f64 {
		let mut t = age - self.delay;
		if t < 0.0 {
			return 0.0;
		}
		if t < self.attack {
			return t / self.attack;
		}
		t -= self.attack;
		let hold = Self::keyed(self.hold, self.key_to_hold, key);
		if t < hold {
			return 1.0;
		}
		t -= hold;
		let decay = Self::keyed(self.decay, self.key_to_decay, key);
		let faded = if decay > 0.0 {
			FADE_DB * t / decay
		} else {
			FADE_DB
		};
		db_to_amplitude(faded.min(self.sustain))
	}

	/// The level of a note `age` seconds old that was let go at `released`.
	pub fn level(&self, age: f64, released: Option<f64>, key: u8) -> f64 {
		match released {
			Some(released) if age > released => {
				let faded = if self.release > 0.0 {
					FADE_DB * (age - released) / self.release
				} else {
					FADE_DB
				};
				self.held(released, key) * db_to_amplitude(faded)
			}
			_ => self.held(age, key),
		}
	}
}
