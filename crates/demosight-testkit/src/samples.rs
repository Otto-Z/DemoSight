//! Sample discovery and SHA-256 hashing for the external `.dem` library.
//!
//! Samples never live in the repository and are never copied. The library path priority is
//! CLI `--samples`, then `DEMOSIGHT_SAMPLES` (or legacy `OTTO_SAMPLES`), then `%USERPROFILE%\\DemoSightSamples` (or legacy `OttoSamples`).

use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Stable, path-free sample identity stored in golden manifests.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SampleIdentity {
    pub file_name: String,
    pub size_bytes: u64,
    pub sha256: String,
}

/// Sample identity plus the local metadata shown in the human-readable sample listing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleListing {
    pub identity: SampleIdentity,
    pub modified_unix_secs: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct SampleSet {
    pub dir: PathBuf,
    pub samples: Vec<SampleListing>,
    pub warnings: Vec<String>,
}

impl SampleSet {
    pub fn identities(&self) -> Vec<SampleIdentity> {
        self.samples
            .iter()
            .map(|sample| sample.identity.clone())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SampleError(pub String);

impl fmt::Display for SampleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SampleError {}

/// Resolve the sample directory using the documented priority. A missing or invalid directory
/// is an explicit error; callers must never silently treat it as an empty passing sample set.
pub fn resolve_samples_dir(cli: Option<&Path>) -> Result<PathBuf, SampleError> {
    if let Some(dir) = cli {
        return validate_dir(dir, "CLI --samples");
    }
    for key in ["DEMOSIGHT_SAMPLES", "OTTO_SAMPLES"] {
        if let Ok(value) = std::env::var(key)
            && !value.trim().is_empty()
        {
            return validate_dir(Path::new(&value), key);
        }
    }
    let Some(profile) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) else {
        return Err(SampleError(
            "no sample directory: set DEMOSIGHT_SAMPLES or pass --samples <dir> (USERPROFILE/HOME is unavailable)".into(),
        ));
    };
    let home = PathBuf::from(profile);
    let preferred = home.join("DemoSightSamples");
    if preferred.is_dir() {
        return validate_dir(&preferred, "default %USERPROFILE%\\DemoSightSamples");
    }
    let legacy = home.join("OttoSamples");
    if legacy.is_dir() {
        return validate_dir(&legacy, "legacy %USERPROFILE%\\OttoSamples");
    }
    validate_dir(&preferred, "default %USERPROFILE%\\DemoSightSamples")
}

fn validate_dir(dir: &Path, source: &str) -> Result<PathBuf, SampleError> {
    if dir.is_dir() {
        Ok(dir.to_path_buf())
    } else {
        Err(SampleError(format!(
            "sample directory from {source} does not exist or is not a directory: {}",
            dir.display()
        )))
    }
}

/// Discover only top-level `.dem` files (extension comparison is ASCII case-insensitive).
/// Files are sorted by file name so output and baselines are deterministic.
pub fn discover_samples(dir: &Path) -> Result<SampleSet, SampleError> {
    if !dir.is_dir() {
        return Err(SampleError(format!(
            "sample directory does not exist or is not a directory: {}",
            dir.display()
        )));
    }
    let read_dir = fs::read_dir(dir).map_err(|error| {
        SampleError(format!(
            "cannot read sample directory {}: {error}",
            dir.display()
        ))
    })?;
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    for entry in read_dir {
        let entry = entry.map_err(|error| {
            SampleError(format!(
                "cannot read an entry in {}: {error}",
                dir.display()
            ))
        })?;
        let path = entry.path();
        let is_dem = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("dem"));
        if is_dem && path.is_file() {
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "<unnamed>".into());
            files.push((name, path));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut samples = Vec::with_capacity(files.len());
    for (file_name, path) in files {
        let metadata = fs::metadata(&path).map_err(|error| {
            SampleError(format!("cannot read metadata for {file_name}: {error}"))
        })?;
        let modified_unix_secs = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs());
        let sha256 = sha256_file(&path)
            .map_err(|error| SampleError(format!("cannot hash sample {file_name}: {error}")))?;
        samples.push(SampleListing {
            identity: SampleIdentity {
                file_name,
                size_bytes: metadata.len(),
                sha256,
            },
            modified_unix_secs,
        });
    }
    if samples.is_empty() {
        return Err(SampleError(format!(
            "no top-level .dem samples found in {}; expected 6-10 real demo files",
            dir.display()
        )));
    }
    let mut warnings = Vec::new();
    if !(6..=10).contains(&samples.len()) {
        warnings.push(format!(
            "sample count is {} (expected 6-10 real demos); golden/perf results are not a complete A0 sample set",
            samples.len()
        ));
    }
    Ok(SampleSet {
        dir: dir.to_path_buf(),
        samples,
        warnings,
    })
}

/// Streaming SHA-256 implementation. Keeping this local avoids adding a dependency just for
/// golden file identities; the standard NIST vectors are covered by unit tests below.
pub fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    Ok(hasher.finalize_hex())
}

pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize_hex()
}

struct Sha256 {
    state: [u32; 8],
    buffer: [u8; 64],
    buffered: usize,
    total_bytes: u64,
}

impl Sha256 {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buffer: [0; 64],
            buffered: 0,
            total_bytes: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bytes = self.total_bytes.wrapping_add(data.len() as u64);
        if self.buffered > 0 {
            let take = (64 - self.buffered).min(data.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buffered = 0;
            }
        }
        while data.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&data[..64]);
            self.compress(&block);
            data = &data[64..];
        }
        if !data.is_empty() {
            self.buffer[..data.len()].copy_from_slice(data);
            self.buffered = data.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_bytes.wrapping_mul(8);
        self.buffer[self.buffered] = 0x80;
        self.buffered += 1;
        if self.buffered > 56 {
            for byte in &mut self.buffer[self.buffered..] {
                *byte = 0;
            }
            let block = self.buffer;
            self.compress(&block);
            self.buffer = [0; 64];
            self.buffered = 0;
        } else {
            for byte in &mut self.buffer[self.buffered..56] {
                *byte = 0;
            }
        }
        self.buffer[56..64].copy_from_slice(&bit_len.to_be_bytes());
        let block = self.buffer;
        self.compress(&block);
        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{word:08x}");
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (index, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
            w[index] = u32::from_be_bytes(*chunk);
        }
        for index in 16..64 {
            let s0 = w[index - 15].rotate_right(7)
                ^ w[index - 15].rotate_right(18)
                ^ (w[index - 15] >> 3);
            let s1 = w[index - 2].rotate_right(17)
                ^ w[index - 2].rotate_right(19)
                ^ (w[index - 2] >> 10);
            w[index] = w[index - 16]
                .wrapping_add(s0)
                .wrapping_add(w[index - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for (index, word) in w.iter().enumerate() {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(Self::K[index])
                .wrapping_add(*word);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        for (state, value) in self.state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *state = state.wrapping_add(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_ID: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let id = TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "demosight-testkit-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn sha256_matches_standard_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn discovery_is_case_insensitive_sorted_and_top_level_only() {
        let dir = temp_dir("discovery");
        fs::write(dir.join("b.DEM"), b"b").unwrap();
        fs::write(dir.join("a.dem"), b"a").unwrap();
        fs::write(dir.join("ignore.txt"), b"x").unwrap();
        fs::create_dir(dir.join("nested")).unwrap();
        fs::write(dir.join("nested").join("nested.dem"), b"n").unwrap();
        let set = discover_samples(&dir).expect("discover");
        let names: Vec<_> = set
            .samples
            .iter()
            .map(|sample| sample.identity.file_name.as_str())
            .collect();
        assert_eq!(names, vec!["a.dem", "b.DEM"]);
        assert_eq!(set.samples[0].identity.size_bytes, 1);
        assert_eq!(set.samples[0].identity.sha256, sha256_hex(b"a"));
        assert!(
            !set.warnings.is_empty(),
            "2 samples must warn about 6-10 range"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn empty_or_missing_sample_directory_is_an_error() {
        let dir = temp_dir("empty");
        let empty = discover_samples(&dir).expect_err("empty dir must fail");
        assert!(empty.0.contains("no top-level .dem"));
        let missing = dir.join("missing");
        let error = resolve_samples_dir(Some(&missing)).expect_err("missing dir must fail");
        assert!(error.0.contains("does not exist"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn six_to_ten_samples_does_not_warn() {
        let dir = temp_dir("range");
        for index in 0..6 {
            fs::write(dir.join(format!("{index}.dem")), [index as u8]).unwrap();
        }
        let set = discover_samples(&dir).expect("discover");
        assert_eq!(set.samples.len(), 6);
        assert!(set.warnings.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
