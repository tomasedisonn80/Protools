use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub const ROOT: &str = "SOUNDCRAFT_TEST_CLOCK_DIR";
const RATE: usize = 384_000;

pub struct Scratch(pub PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub fn runner(manifest: &Path) -> Scratch {
    let scratch = Scratch(std::env::temp_dir().join(format!("sc-alsa-clock-{}", std::process::id())));
    let p = &scratch.0;
    fs::create_dir(p).unwrap();
    let flags = Command::new("pkg-config").args(["--cflags", "--libs", "alsa"]).output().unwrap();
    assert!(flags.status.success(), "{}", String::from_utf8_lossy(&flags.stderr));
    let driver = p.join("libasound_module_ctl_dex_clock.so");
    let fixture = manifest.join("tests/fixtures/alsa_clock_control.c");
    let build = Command::new("cc")
        .args(["-std=c11", "-D_POSIX_C_SOURCE=200809L", "-Wall", "-Wextra", "-Werror", "-fPIC", "-DPIC", "-shared"])
        .arg(fixture)
        .args(String::from_utf8(flags.stdout).unwrap().split_whitespace())
        .arg("-o")
        .arg(&driver)
        .output()
        .unwrap();
    assert!(build.status.success(), "{}", String::from_utf8_lossy(&build.stderr));
    fs::write(p.join("fixture.conf"), format!("ctl_type.dex_clock {{ lib \"{}\" }}\nctl.dexclock {{ type dex_clock }}\n", driver.display())).unwrap();
    scratch
}

/// Independently count edges over an observed capture window, not the driver setting.
pub fn observe_rate(line: &[u8]) -> Option<u32> {
    let starts: Vec<_> = line.windows(2).enumerate().filter_map(|(i, pair)| (pair == [0, 255]).then_some(i + 1)).collect();
    let since = starts.last()?.checked_sub(*starts.first()?)?;
    if starts.len() < 8 || since == 0 {
        return None;
    }
    Some((RATE * (starts.len() - 1) / since) as u32)
}

pub fn independent_source(root: &Path, frequency: usize) {
    let samples: Vec<_> = (0..3840).map(|sample| if frequency != 0 && (sample * frequency) % RATE >= RATE / 2 { 255u8 } else { 0 }).collect();
    fs::write(root.join("word-in.pcm"), samples).unwrap();
}
