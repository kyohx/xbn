use std::{env, fs, path::Path, process::Command};

use crate::native::{
    TemporaryDirectory, check_link_result, stage_executable, stage_libraries, write_object,
};
use crate::project::LibraryInput;

// The packaging script generates FILES and LINK_INPUTS from the build toolchain.
include!(env!("XBN_WINDOWS_BUNDLE"));

pub struct BundledLinker(TemporaryDirectory);

impl BundledLinker {
    pub fn open() -> Result<Option<Self>, String> {
        let scratch = TemporaryDirectory::new(&env::temp_dir())?;
        for &(name, bytes) in FILES {
            fs::write(scratch.path().join(name), bytes)
                .map_err(|error| format!("{name}: リンク用ファイルを展開できません: {error}"))?;
        }
        Ok(Some(Self(scratch)))
    }

    pub fn link(
        &self,
        object: &[u8],
        external: &[LibraryInput],
        output: &Path,
    ) -> Result<(), String> {
        let scratch = self.0.path();
        stage_executable(output, |staged, executable| {
            let input = staged.join("program.obj");
            write_object(&input, object)?;
            let mut command = Command::new(scratch.join("ld.lld.exe"));
            command
                .current_dir(scratch)
                .args([
                    "-m",
                    "i386pep",
                    "--subsystem",
                    "console",
                    "--gc-sections",
                    "-o",
                ])
                .arg(executable);
            for &name in LINK_INPUTS {
                if name == "program.obj" {
                    command.arg(&input).args(stage_libraries(staged, external)?);
                } else {
                    command.arg(name);
                }
            }
            check_link_result(
                command
                    .output()
                    .map_err(|error| format!("内蔵リンカを起動できません: {error}"))?,
            )
        })
    }
}
