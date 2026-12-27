// SPDX-License-Identifier: GPL-2.0-only
//! Alpine Linux's static busybox: a real Linux program to test our system
//! calls with. It is fetched once, never committed, and never run on the
//! host. Linux counterpart: none.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Alpine's package: a gzip tar with the program in it.
pub const URL: &str = "https://dl-cdn.alpinelinux.org/alpine/edge/main/aarch64/busybox-static-1.38.0-r13.apk";
/// The SHA-256 of the program, `bin/busybox.static`.
///
/// Alpine's signature on the package is checked by hand (`README.md`, "Check
/// the signature"), before this value is trusted and before it ever changes.
/// Checked on: 2026-12-26, on the test PC.
pub const SHA256: &str = "ac12e7db314c76699e3d9db229458fe952e7f1292cc5916cbdedabfe20812ad5";
/// The names that the program gets in `/bin`, besides `busybox`: it does what
/// its name says.
pub const APPLETS: &[&str] = &[
    "cat", "date", "echo", "env", "false", "free", "grep", "head", "ls", "mkdir", "poweroff", "ps", "pwd", "rmdir",
    "setsid", "sh", "sleep", "sort", "top", "true", "uname", "uptime", "wc",
];

/// The program's name in the package.
const MEMBER: &str = "bin/busybox.static";
/// How a gzip file starts.
const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];

/// Where the program is kept. Git ignores it (`third_party/.gitignore`).
fn kept_at() -> PathBuf {
    crate::root().join("third_party/busybox/busybox.static")
}

/// Gets the program, checks its hash and keeps it. It comes from Alpine, or
/// from the file `from`: the program itself, or the package.
pub fn fetch(from: Option<&Path>) -> Result<(), String> {
    let work = crate::target_dir()?.join("fetch-busybox");
    let len = install(from, &kept_at(), &work, SHA256)?;
    println!("busybox: {len} bytes, SHA-256 ok");
    Ok(())
}

/// The program. Its hash is checked every time.
pub fn load() -> Result<Vec<u8>, String> {
    load_from(&kept_at(), SHA256)
}

fn load_from(path: &Path, want: &str) -> Result<Vec<u8>, String> {
    if !path.exists() {
        return Err("busybox is missing. Run: cargo xtask fetch-busybox".to_string());
    }
    let program = read(path)?;
    check_hash(&program, want)?;
    Ok(program)
}

/// Puts the program into `dest` if its hash is `want`, and returns its
/// length. `work` is a directory only for this; it is gone afterwards, so a
/// download with a wrong hash is, too.
fn install(from: Option<&Path>, dest: &Path, work: &Path, want: &str) -> Result<usize, String> {
    let _ = fs::remove_dir_all(work);
    fs::create_dir_all(work).map_err(|e| format!("cannot create {}: {e}", work.display()))?;
    let installed = get(from, work).and_then(|program| {
        check_hash(&program, want)?;
        // The bytes that were checked, not a file that could be another one.
        let checked = work.join("checked");
        write(&checked, &program)?;
        let dir = dest.parent().ok_or("no directory for busybox")?;
        fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        fs::rename(&checked, dest).map_err(|e| format!("cannot move busybox to {}: {e}", dest.display()))?;
        Ok(program.len())
    });
    let _ = fs::remove_dir_all(work);
    installed
}

/// The bytes of the program, not checked.
fn get(from: Option<&Path>, work: &Path) -> Result<Vec<u8>, String> {
    let package = work.join("busybox.apk");
    let bytes = match from {
        Some(path) => read(path)?,
        None => {
            let mut curl = Command::new("curl");
            curl.args(["-fL", "--proto", "=https", "--max-time", "120", "-o"]).arg(&package).arg(URL);
            crate::run(curl, "curl (busybox)")?;
            read(&package)?
        }
    };
    if !bytes.starts_with(&GZIP_MAGIC) {
        return Ok(bytes);
    }
    write(&package, &bytes)?;
    let mut tar = Command::new("tar");
    tar.current_dir(work).args(["-xzf", "busybox.apk", MEMBER]);
    crate::run(tar, "tar (busybox)")?;
    read(&work.join(MEMBER))
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn check_hash(program: &[u8], want: &str) -> Result<(), String> {
    let found: String = sha256(program).iter().map(|b| format!("{b:02x}")).collect();
    if found == want {
        Ok(())
    } else {
        Err(format!("busybox has the wrong SHA-256, so it is not used\n  expected {want}\n  found    {found}"))
    }
}

/// The first 32 bits of the fractional parts of the cube roots of the first
/// 64 primes (FIPS 180-4, 4.2.2).
const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// The SHA-256 of `data` (FIPS 180-4, 6.2). Our own, because the project has
/// no outside crates.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    // The same for the square roots of the first 8 primes (5.3.3).
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    // A 1 bit, zeros, and the length in bits, up to a multiple of 64 bytes.
    let mut message = data.to_vec();
    message.push(0x80);
    message.resize((data.len() + 9).next_multiple_of(64) - 8, 0);
    message.extend((data.len() as u64 * 8).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        compress(&mut h, block);
    }
    let mut out = [0; 32];
    for (bytes, word) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *bytes = word.to_be_bytes();
    }
    out
}

fn compress(h: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *word = u32::from_be_bytes(*bytes);
    }
    for i in 16..64 {
        let (x, y) = (w[i - 15], w[i - 2]);
        let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
        let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
        w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
    }
    let mut state = *h;
    for (k, w) in K.into_iter().zip(w) {
        let [a, b, c, d, e, f, g, last] = state;
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let choice = (e & f) ^ (!e & g);
        let t1 = last.wrapping_add(s1).wrapping_add(choice).wrapping_add(k).wrapping_add(w);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let majority = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(majority);
        state = [t1.wrapping_add(t2), a, b, c, d.wrapping_add(t1), e, f, g];
    }
    for (h, s) in h.iter_mut().zip(state) {
        *h = h.wrapping_add(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::temp_dir::TempDir;

    /// A small program, and its hash.
    const ABC: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    /// The values are from `sha256sum`.
    #[test]
    fn sha256_vectors() {
        let hash = |data: &[u8], want| assert_eq!(check_hash(data, want), Ok(()), "{} bytes", data.len());
        hash(b"", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        hash(b"abc", ABC);
        // Around the places where the padding needs one more block.
        hash(&[b'a'; 55], "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318");
        hash(&[b'a'; 56], "b35439a4ac6f0948b6d6f9e3c6af0f5f590ce20f1bde7090ef7970686ec6738a");
        hash(&[b'a'; 63], "7d3e74a05d7db15bce4ad9ec0658ea98e3f06eeecf16b4c6fff2da457ddc2f34");
        hash(&[b'a'; 64], "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb");
        hash(&[b'a'; 65], "635361c48bb9eab14198e76ea8ab7f1a41685d6ad62aa9146d301d4f17eb0ae0");
        hash(&vec![b'a'; 1_000_000], "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    #[test]
    fn wrong_hash_is_refused_and_removed() {
        let dir = TempDir::new("wrong_hash");
        let (from, dest, work) = (dir.0.join("mine"), dir.0.join("kept/busybox.static"), dir.0.join("work"));
        fs::write(&from, b"abd").unwrap();
        let error = install(Some(&from), &dest, &work, ABC).unwrap_err();
        assert!(error.contains(ABC) && error.contains("a52d159f262b2c6ddb724a61840befc36eb30c88877a4030b65cbe86298449c9"), "{error}");
        // The user's own file stays.
        assert!(!dest.exists() && !work.exists() && from.exists());
        // A kept file that changed later is refused, too.
        fs::create_dir(dir.0.join("kept")).unwrap();
        fs::write(&dest, b"abd").unwrap();
        assert!(load_from(&dest, ABC).unwrap_err().contains("wrong SHA-256"));
    }

    #[test]
    fn a_missing_file_says_what_to_do() {
        let dir = TempDir::new("missing_busybox");
        let error = load_from(&dir.0.join("no"), ABC).unwrap_err();
        assert_eq!(error, "busybox is missing. Run: cargo xtask fetch-busybox");
    }

    #[test]
    fn file_argument_accepts_program_or_apk() {
        let dir = TempDir::new("program_or_apk");
        let program = dir.0.join("bin/busybox.static");
        fs::create_dir(dir.0.join("bin")).unwrap();
        fs::write(&program, b"abc").unwrap();
        let package = dir.0.join("package");
        let mut tar = Command::new("tar");
        tar.arg("-czf").arg(&package).arg("-C").arg(&dir.0).arg(MEMBER);
        assert!(tar.status().unwrap().success());

        let work = dir.0.join("work");
        for from in [program, package] {
            let dest = dir.0.join("kept/busybox.static");
            assert_eq!(install(Some(&from), &dest, &work, ABC), Ok(3), "{}", from.display());
            assert_eq!(load_from(&dest, ABC).as_deref(), Ok(&b"abc"[..]));
            assert!(!work.exists());
            fs::remove_file(&dest).unwrap();
        }
    }
}
