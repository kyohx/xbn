use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Take};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use crate::native::{TemporaryDirectory, link_bundled_object};

use crate::project::LibraryInput;

const BUNDLE_MAGIC: &[u8] = b"XBN-LINUX-BUNDLE-v2";
const NUMBER_WIDTH: usize = 20;
const LINK_INPUTS: &[&str] = &[
    "crt1.o",
    "crti.o",
    "crtbegin.o",
    "crtend.o",
    "crtn.o",
    "libc.a",
    "libunwind.a",
    "runtime.o",
];

pub struct BundledLinker {
    scratch: TemporaryDirectory,
}

impl BundledLinker {
    pub fn open() -> Result<Option<Self>, String> {
        let Some(mut bundle) =
            Bundle::open().map_err(|error| format!("内蔵リンカを読み込めません: {error}"))?
        else {
            return Ok(None);
        };
        let scratch = TemporaryDirectory::new(&std::env::temp_dir())?;
        bundle.extract(scratch.path()).map_err(|error| {
            format!(
                "{}: リンク用ファイルを展開できません: {error}",
                scratch.path().display()
            )
        })?;
        Ok(Some(Self { scratch }))
    }

    pub fn link(
        &self,
        object: &[u8],
        external: &[LibraryInput],
        output: &Path,
    ) -> Result<(), String> {
        let scratch = self.scratch.path();
        let mut command = Command::new(scratch.join("rust-lld"));
        command
            .env("LD_LIBRARY_PATH", scratch)
            .current_dir(scratch)
            .args([
                "-flavor",
                "gnu",
                "-static",
                "-z",
                "noexecstack",
                "--eh-frame-hdr",
                "--gc-sections",
            ])
            .args(["crt1.o", "crti.o", "crtbegin.o", "runtime.o"]);
        // The input object must precede the static libraries in the link.
        link_bundled_object(
            command,
            object,
            &[] as &[&str],
            external,
            &[
                "--start-group",
                "libunwind.a",
                "libc.a",
                "--end-group",
                "crtend.o",
                "crtn.o",
            ],
            output,
        )
    }
}

// After the ELF file, each payload field is a 20-digit byte count followed by
// its contents. The footer holds the payload's absolute offset and the magic.
struct Bundle(Take<File>);

pub(super) fn has_bundle() -> Result<bool, String> {
    Bundle::open()
        .map(|bundle| bundle.is_some())
        .map_err(|error| format!("内蔵リンカを読み込めません: {error}"))
}

impl Bundle {
    fn open() -> io::Result<Option<Self>> {
        let mut file = File::open("/proc/self/exe")?;
        let footer_size = (NUMBER_WIDTH + BUNDLE_MAGIC.len()) as u64;
        let Some(footer) = file.metadata()?.len().checked_sub(footer_size) else {
            return Ok(None);
        };
        file.seek(SeekFrom::Start(footer + NUMBER_WIDTH as u64))?;
        let mut magic = [0; BUNDLE_MAGIC.len()];
        file.read_exact(&mut magic)?;
        if magic != BUNDLE_MAGIC {
            return Ok(None);
        }
        file.seek(SeekFrom::Start(footer))?;
        let offset = read_number(&mut file)?;
        if offset >= footer {
            return Err(invalid_bundle());
        }
        file.seek(SeekFrom::Start(offset))?;
        Ok(Some(Self(file.take(footer - offset))))
    }

    fn extract(&mut self, destination: &Path) -> io::Result<()> {
        let name_length = read_number(&mut self.0)?;
        let mut name = String::new();
        if name_length > 128
            || (&mut self.0).take(name_length).read_to_string(&mut name)? as u64 != name_length
            || !name.starts_with("libLLVM.so.")
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
        {
            return Err(invalid_bundle());
        }
        let linker = destination.join("rust-lld");
        self.extract_file(&linker)?;
        fs::set_permissions(linker, fs::Permissions::from_mode(0o700))?;
        self.extract_file(&destination.join(name))?;
        for input in LINK_INPUTS {
            self.extract_file(&destination.join(input))?;
        }
        if self.0.limit() != 0 {
            return Err(invalid_bundle());
        }
        Ok(())
    }

    fn extract_file(&mut self, path: &Path) -> io::Result<()> {
        let size = read_number(&mut self.0)?;
        if size == 0 || size > self.0.limit() {
            return Err(invalid_bundle());
        }
        let written = io::copy(&mut (&mut self.0).take(size), &mut File::create(path)?)?;
        if written != size {
            return Err(invalid_bundle());
        }
        Ok(())
    }
}

fn read_number(input: &mut impl Read) -> io::Result<u64> {
    let mut digits = [0; NUMBER_WIDTH];
    input.read_exact(&mut digits)?;
    std::str::from_utf8(&digits)
        .ok()
        .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse().ok())
        .ok_or_else(invalid_bundle)
}

fn invalid_bundle() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "不正な内蔵リンカデータ")
}
