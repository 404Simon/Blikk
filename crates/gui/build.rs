use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};

const TEXTS: &str = "locales";
const FONT: &str = "https://raw.githubusercontent.com/google/fonts/ba5b6e57f9ba58c967fbe54dafb5eaa12fcc77c9/ofl/figtree/Figtree%5Bwght%5D.ttf";
const HASH: &str = "26ad3db9b31ff7dde67a91ff515d022d2f495cd506590699cf264f0bfe6fb714";

fn main() -> Result<(), Box<dyn Error>> {
    println!("cargo:rerun-if-changed=build.rs");
    let output = PathBuf::from(env::var_os("OUT_DIR").ok_or("cargo did not set OUT_DIR")?);
    rune_i18n::codegen::generate(Path::new(TEXTS), &output)?;
    download_font(&output.join("figtree.ttf"))
}

fn download_font(font: &Path) -> Result<(), Box<dyn Error>> {
    if is_intact(font) {
        return Ok(());
    }
    let status = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location"])
        .args(["--retry", "5", "--output"])
        .arg(font)
        .arg(FONT)
        .status()?;
    if !status.success() {
        return Err("could not download the font".into());
    }
    if !is_intact(font) {
        return Err("the font has the wrong checksum".into());
    }
    Ok(())
}

fn is_intact(font: &Path) -> bool {
    fs::read(font).is_ok_and(|bytes| HEXLOWER.encode(&Sha256::digest(bytes)) == HASH)
}
