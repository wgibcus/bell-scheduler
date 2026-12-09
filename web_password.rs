use std::{fmt::Write, fs, io, path::Path};

const ROUNDS: u32 = 600_000;

pub struct Verifier {
    salt: [u8; 16],
    hash: [u8; 32],
}

pub fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    #[cfg(feature = "egui-desktop")]
    getrandom::fill(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    #[cfg(not(feature = "egui-desktop"))]
    {
        #[link(name = "bcrypt")]
        extern "system" {
            fn BCryptGenRandom(handle: isize, buffer: *mut u8, size: u32, flags: u32) -> i32;
        }
        let size = u32::try_from(N).map_err(io::Error::other)?;
        // BCRYPT_USE_SYSTEM_PREFERRED_RNG
        if unsafe { BCryptGenRandom(0, bytes.as_mut_ptr(), size, 2) } < 0 {
            return Err(io::Error::other("Could not generate secure random bytes"));
        }
    }
    Ok(bytes)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

pub fn matches(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0, |diff, (x, y)| diff | (x ^ y)) == 0
}

impl Verifier {
    pub fn load(path: &Path) -> io::Result<Self> {
        let data = fs::read(path)?;
        if data.len() != 49 || data[0] != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid password file",
            ));
        }
        Ok(Self {
            salt: data[1..17].try_into().unwrap(),
            hash: data[17..].try_into().unwrap(),
        })
    }

    pub fn set(path: &Path, password: &str) -> io::Result<Self> {
        if password.chars().count() < 12 || password.len() > 256 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Use at least 12 characters and no more than 256 bytes.",
            ));
        }
        let salt = random()?;
        let hash = derive(password.as_bytes(), &salt)?;
        let mut data = vec![1];
        data.extend(salt);
        data.extend(hash);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temporary = path.with_extension("password-new");
        fs::write(&temporary, data)?;
        fs::rename(temporary, path)?;
        Ok(Self { salt, hash })
    }

    pub fn verify(&self, password: &str) -> bool {
        password.len() <= 256
            && derive(password.as_bytes(), &self.salt).is_ok_and(|hash| matches(&hash, &self.hash))
    }
}

#[cfg(target_os = "macos")]
fn derive(password: &[u8], salt: &[u8; 16]) -> io::Result<[u8; 32]> {
    extern "C" {
        fn CCKeyDerivationPBKDF(
            algorithm: u32,
            password: *const u8,
            password_len: usize,
            salt: *const u8,
            salt_len: usize,
            prf: u32,
            rounds: u32,
            output: *mut u8,
            output_len: usize,
        ) -> i32;
    }
    let mut hash = [0; 32];
    // CommonCrypto constants kCCPBKDF2 and kCCPRFHmacAlgSHA256.
    let status = unsafe {
        CCKeyDerivationPBKDF(
            2,
            password.as_ptr(),
            password.len(),
            salt.as_ptr(),
            salt.len(),
            3,
            ROUNDS,
            hash.as_mut_ptr(),
            hash.len(),
        )
    };
    (status == 0)
        .then_some(hash)
        .ok_or_else(|| io::Error::other("Password hashing failed"))
}

#[cfg(windows)]
fn derive(password: &[u8], salt: &[u8; 16]) -> io::Result<[u8; 32]> {
    use std::ffi::c_void;
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptOpenAlgorithmProvider(
            handle: *mut *mut c_void,
            algorithm: *const u16,
            implementation: *const u16,
            flags: u32,
        ) -> i32;
        fn BCryptDeriveKeyPBKDF2(
            handle: *mut c_void,
            password: *const u8,
            password_len: u32,
            salt: *const u8,
            salt_len: u32,
            rounds: u64,
            output: *mut u8,
            output_len: u32,
            flags: u32,
        ) -> i32;
        fn BCryptCloseAlgorithmProvider(handle: *mut c_void, flags: u32) -> i32;
    }
    let mut handle = std::ptr::null_mut();
    let algorithm: Vec<_> = "SHA256\0".encode_utf16().collect();
    // BCRYPT_ALG_HANDLE_HMAC_FLAG selects the HMAC provider required by PBKDF2.
    let status = unsafe {
        BCryptOpenAlgorithmProvider(&mut handle, algorithm.as_ptr(), std::ptr::null(), 8)
    };
    if status < 0 {
        return Err(io::Error::other(
            "Could not open the password hashing provider",
        ));
    }
    let mut hash = [0; 32];
    let status = unsafe {
        let status = BCryptDeriveKeyPBKDF2(
            handle,
            password.as_ptr(),
            password.len() as u32,
            salt.as_ptr(),
            salt.len() as u32,
            u64::from(ROUNDS),
            hash.as_mut_ptr(),
            hash.len() as u32,
            0,
        );
        BCryptCloseAlgorithmProvider(handle, 0);
        status
    };
    (status >= 0)
        .then_some(hash)
        .ok_or_else(|| io::Error::other("Password hashing failed"))
}
