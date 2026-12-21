//! Portable server export checks shared by the publisher and the isolated worker.
//! These are compatibility checks. Only the runtime can isolate a server.
use super::{Recipe, SOURCE_BYTES, SOURCE_FILE_BYTES, source_path};
use crate::{artifact, publish_limits::FILE_COUNT};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
};

pub const VERSION: u32 = 1;
pub const ABI: &str = "static-elf";

// A publisher can prepare either target. Only a native worker may advertise it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Target {
    pub platform: &'static str,
    pub(crate) docker_arch: &'static str,
    machine: u16,
}

pub const ARM64: Target = Target {
    platform: "linux-arm64",
    docker_arch: "arm64",
    machine: 183,
};
pub const X86_64: Target = Target {
    platform: "linux-x86_64",
    docker_arch: "amd64",
    machine: 62,
};

impl Target {
    pub fn host() -> Result<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "aarch64") => Ok(ARM64),
            ("linux", "x86_64") => Ok(X86_64),
            _ => anyhow::bail!("executable hosting requires Linux ARM64 or x86-64"),
        }
    }

    pub fn check_recipe(self, recipe: &Recipe) -> Result<()> {
        ensure!(
            check_recipe(recipe)? == self,
            "This Infuser requires server.platform {}",
            self.platform
        );
        Ok(())
    }

    pub fn capability(self) -> Value {
        json!({"runtime":"executable","version":VERSION,"platform":self.platform,"abi":ABI,
        "max_entry_bytes":SOURCE_BYTES,"max_file_bytes":SOURCE_FILE_BYTES,
        "max_source_bytes":SOURCE_BYTES,"max_files":FILE_COUNT,"port":8080})
    }
}

pub fn require_host(recipe: &Recipe, recipes: &[Value]) -> Result<()> {
    let target = check_recipe(recipe)?;
    let required = target.capability();
    let offered = recipes
        .iter()
        .find(|r| r["runtime"] == "executable")
        .and_then(|r| r["platform"].as_str())
        .unwrap_or("none");
    ensure!(
        recipes.iter().any(|r| required
            .as_object()
            .unwrap()
            .iter()
            .all(|(k, v)| r[k] == *v)),
        "This Infuser does not offer executable recipe v{VERSION} ({}, {ABI}). Advertised executable platform: {offered}. No build was created.",
        target.platform
    );
    Ok(())
}

fn check_recipe(recipe: &Recipe) -> Result<Target> {
    ensure!(
        recipe.runtime == "executable" && recipe.node_major.is_none(),
        "Use runtime executable without node_major"
    );
    ensure!(valid_path(&recipe.entry), "invalid executable entry path");
    [ARM64, X86_64]
        .into_iter()
        .find(|target| recipe.platform.as_deref() == Some(target.platform))
        .context("Use server.platform linux-arm64 or linux-x86_64")
}

/// A canonicalized path alone would silently follow a symlink to another export.
pub fn root(project: &Path, dir: &Path) -> Result<PathBuf> {
    let mut path = project.to_owned();
    for part in dir.components() {
        if part == Component::CurDir {
            continue;
        }
        ensure!(
            matches!(part, Component::Normal(_)),
            "server.dir must be relative to the project"
        );
        path.push(part);
        ensure!(
            path.symlink_metadata()?.is_dir(),
            "server.dir must contain only real directories"
        );
    }
    ensure!(
        path != project,
        "use a separate server.dir inside the project"
    );
    let canonical = path.canonicalize()?;
    ensure!(
        canonical.starts_with(project) && canonical != project,
        "server.dir escaped the project"
    );
    Ok(canonical)
}

pub fn valid_path(name: &str) -> bool {
    source_path(name)
        && name.split('/').all(|part| {
            let lower = part.to_ascii_lowercase();
            !part.starts_with(' ')
                && !part.ends_with([' ', '.'])
                && !matches!(
                    lower.as_str(),
                    "credentials.json"
                        | "id_rsa"
                        | "id_ed25519"
                        | "infuser.game.json"
                        | "dockerfile"
                        | "node_modules"
                )
                && ![
                    ".credentials.json",
                    ".secret",
                    ".pem",
                    ".key",
                    ".p12",
                    ".pfx",
                    ".map",
                ]
                .iter()
                .any(|s| lower.ends_with(s))
        })
}

pub fn file_limit(recipe: &Recipe, path: &str) -> u64 {
    if recipe.runtime == "executable" && path == recipe.entry {
        SOURCE_BYTES
    } else {
        SOURCE_FILE_BYTES as u64
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    pub sizes: BTreeMap<String, u64>,
    pub sha256: BTreeMap<String, String>,
}

impl Inventory {
    pub fn scan(recipe: &Recipe, root: &Path) -> Result<Self> {
        let target = check_recipe(recipe)?;
        ensure!(
            root.symlink_metadata()?.is_dir(),
            "expected a private server folder"
        );
        let mut files = Self::default();
        let mut total = 0;
        let mut dirs = vec![PathBuf::new()];
        while let Some(dir) = dirs.pop() {
            let mut paths = BTreeSet::new();
            let mut entries = fs::read_dir(root.join(&dir))?.peekable();
            ensure!(
                entries.peek().is_some(),
                "empty server folder {}",
                dir.display()
            );
            for e in entries {
                let e = e?;
                let relative = dir.join(e.file_name());
                let name = relative
                    .to_str()
                    .context("non-UTF8 server path")?
                    .replace(std::path::MAIN_SEPARATOR, "/");
                ensure!(valid_path(&name), "invalid or private server file: {name}");
                ensure!(
                    paths.insert(name.to_ascii_lowercase()),
                    "ambiguous server path: {name}"
                );
                ensure!(paths.len() <= FILE_COUNT, "too many server paths");
                let m = e.path().symlink_metadata()?;
                if m.is_dir() {
                    dirs.push(relative);
                    continue;
                }
                ensure!(m.is_file(), "expected a regular server file: {name}");
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    ensure!(m.nlink() == 1, "server files cannot be hard links: {name}");
                }
                ensure!(files.sizes.len() < FILE_COUNT, "too many server files");
                ensure!(
                    m.len() <= file_limit(recipe, &name),
                    "server file exceeds the size limit: {name}"
                );
                total += m.len();
                ensure!(
                    total <= SOURCE_BYTES,
                    "server bundle exceeds {} bytes",
                    SOURCE_BYTES
                );
                files.sizes.insert(name, m.len());
            }
        }
        ensure!(
            files.sizes.contains_key(&recipe.entry),
            "missing server entry {}",
            recipe.entry
        );
        check_elf(&root.join(&recipe.entry), target)?;
        for path in files.sizes.keys() {
            files
                .sha256
                .insert(path.clone(), artifact::sha256_file(&root.join(path))?);
        }
        Ok(files)
    }
    /// Bundlers can copy public/ into a separate output tree. Check bytes
    /// as well as roots and pin these exact hashes through reuse and upload.
    pub fn public_hashes(
        &self,
        source: &Path,
        files: &[(String, PathBuf)],
    ) -> Result<BTreeMap<String, String>> {
        let private: BTreeSet<_> = self.sha256.values().collect();
        let mut hashes = BTreeMap::new();
        for (name, path) in files {
            ensure!(
                !path.canonicalize()?.starts_with(source),
                "server file in public export: {name}"
            );
            let hash = artifact::sha256_file(path)?;
            ensure!(
                path.metadata()?.len() == 0 || !private.contains(&hash),
                "private server file copied into public export: {name}"
            );
            ensure!(
                hashes.insert(name.clone(), hash).is_none(),
                "duplicate public file: {name}"
            );
        }
        Ok(hashes)
    }
    pub fn read_upload(&self, path: &Path, name: &str) -> Result<Vec<u8>> {
        let expected = self.sizes.get(name).context("unexpected server path")?;
        ensure!(
            path.symlink_metadata()?.is_file(),
            "expected a regular server file"
        );
        let mut bytes = Vec::with_capacity(*expected as usize);
        fs::File::open(path)?
            .take(*expected + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() as u64 == *expected
                && artifact::sha256(bytes.as_slice())? == self.sha256[name],
            "{name} changed during publication"
        );
        Ok(bytes)
    }
    pub fn verify(&self, root: &Path, recipe: &Recipe) -> Result<()> {
        ensure!(
            *self == Self::scan(recipe, root)?,
            "server export changed during publication"
        );
        Ok(())
    }
}

// Read only bounded ELF64 program headers and dynamic tags. Static PIE may
// carry relocations in PT_DYNAMIC without needing a loader or shared objects.
pub fn check_elf(path: &Path, target: Target) -> Result<()> {
    let mut file = fs::File::open(path)?;
    let size = file.metadata()?.len();
    let mut header = [0u8; 64];
    file.read_exact(&mut header)
        .context("incomplete ELF header")?;
    let u16_at = |at| u16::from_le_bytes(header[at..at + 2].try_into().unwrap());
    let word = |bytes: &[u8], at| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap());
    ensure!(
        &header[..7] == b"\x7fELF\x02\x01\x01"
            && matches!(header[7], 0 | 3)
            && matches!(u16_at(16), 2 | 3)
            && u16_at(18) == target.machine
            && header[20..24] == [1, 0, 0, 0]
            && u16_at(52) == 64
            && u16_at(54) == 56,
        "expected a static {} executable",
        target.platform
    );
    let entry = word(&header, 24);
    let table = word(&header, 32);
    let count = u16_at(56);
    ensure!(
        (1..=128).contains(&count)
            && table >= 64
            && table <= size.saturating_sub(u64::from(count) * 56),
        "invalid ELF program table"
    );
    let mut code = false;
    let mut dynamic = false;
    for i in 0..count {
        file.seek(SeekFrom::Start(table + u64::from(i) * 56))?;
        let mut ph = [0u8; 56];
        file.read_exact(&mut ph)?;
        let offset = word(&ph, 8);
        let address = word(&ph, 16);
        let len = word(&ph, 32);
        ensure!(
            offset <= size && len <= size - offset,
            "invalid ELF segment"
        );
        match u32::from_le_bytes(ph[..4].try_into().unwrap()) {
            1 => {
                let memory = word(&ph, 40);
                let align = word(&ph, 48);
                ensure!(
                    len <= memory
                        && address.checked_add(memory).is_some()
                        && address % 4096 == offset % 4096
                        && (align <= 1
                            || (align.is_power_of_two() && address % align == offset % align)),
                    "invalid load segment"
                );
                code |= ph[4] & 1 != 0 && entry >= address && entry - address < len;
            }
            2 => {
                ensure!(
                    !dynamic && len <= 65536 && len.is_multiple_of(16),
                    "invalid dynamic table"
                );
                dynamic = true;
                file.seek(SeekFrom::Start(offset))?;
                let mut tags = vec![0; len as usize];
                file.read_exact(&mut tags)?;
                let mut terminated = false;
                for pair in tags.as_chunks::<16>().0 {
                    match word(pair, 0) {
                        0 => {
                            terminated = true;
                            break;
                        }
                        1 | 0x7fff_fffd | 0x7fff_ffff => {
                            anyhow::bail!("server cannot depend on shared libraries")
                        }
                        _ => {}
                    }
                }
                ensure!(terminated, "unterminated dynamic table");
            }
            3 => anyhow::bail!("server must be static, without a dynamic interpreter"),
            _ => {}
        }
    }
    ensure!(code, "ELF entry is outside executable segments");
    Ok(())
}

/// Reject file/directory conflicts and case aliases at any component.
pub fn conflicts(existing: &str, candidate: &str) -> bool {
    if existing == candidate {
        return false;
    }
    let mut left = existing.split('/');
    let mut right = candidate.split('/');
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) if a == b => continue,
            (Some(a), Some(b)) => return a.eq_ignore_ascii_case(b),
            _ => return true,
        }
    }
}
