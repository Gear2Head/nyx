//! Where the voice files live: `models\tts`, filled once from the bench folder the voices were
//! chosen in. The bench folder is only read, never changed; its owner deletes it.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::{Kind, Paths, VOICES};

/// One copy at a time, so a start and a download never copy the same file twice.
static BUSY: Mutex<()> = Mutex::new(());

/// `%LOCALAPPDATA%\GearTech\Nyx\models\tts`.
pub fn models(local: &Path) -> Paths {
    Paths {
        root: local.join(r"GearTech\Nyx\models\tts"),
        bench: false,
    }
}

/// `%LOCALAPPDATA%\GearTech\Nyx\tts-bench`, where the voices were chosen.
pub fn bench(local: &Path) -> Paths {
    Paths {
        root: local.join(r"GearTech\Nyx\tts-bench"),
        bench: true,
    }
}

/// The bench folder while only it has a server; the copy puts the server in last, so a
/// `models\tts` with one is complete.
pub fn choose(local: &Path) -> Paths {
    let (new, old) = (models(local), bench(local));
    if !new.server().is_file() && old.server().is_file() {
        old
    } else {
        new
    }
}

/// The files the catalogue needs, as (bench, `models\tts`) pairs, without the server folder.
fn files(from: &Paths, to: &Paths) -> Vec<(PathBuf, PathBuf)> {
    let mut pairs = Vec::new();
    for voice in &VOICES {
        match voice.kind {
            Kind::Vox { model, reference } => {
                pairs.push((from.model(model), to.model(model)));
                for name in [format!("{reference}.wav"), format!("{reference}.txt")] {
                    pairs.push((from.reference(&name), to.reference(&name)));
                }
            }
            Kind::Pocket { reference } => {
                pairs.push((
                    from.model(crate::Model::Pocket),
                    to.model(crate::Model::Pocket),
                ));
                pairs.push((from.reference(reference), to.reference(reference)));
            }
            Kind::PocketBuiltin { file } => {
                pairs.push((
                    from.model(crate::Model::Pocket),
                    to.model(crate::Model::Pocket),
                ));
                if let (Some(a), Some(b)) = (from.pocket_voice(file), to.pocket_voice(file)) {
                    pairs.push((a, b));
                }
            }
            Kind::Windows => {}
        }
    }
    pairs.sort();
    pairs.dedup();
    pairs
}

/// Copies what the catalogue needs from the bench folder to `models\tts`: a file only while the
/// bench has it and `models\tts` does not, each checked by size and SHA-256 before it takes its
/// name. Returns how many files it copied; nothing in the bench folder changes.
pub fn migrate(local: &Path) -> io::Result<usize> {
    let _busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
    copy_over(&bench(local), &models(local))
}

fn copy_over(from: &Paths, to: &Paths) -> io::Result<usize> {
    if from.root == to.root || !from.root.is_dir() {
        return Ok(0);
    }
    let files = files(from, to);
    // A copy cut off when Nyx closed leaves a part file or folder; nothing else is named so.
    let mut folders: Vec<&Path> = files.iter().filter_map(|(_, dest)| dest.parent()).collect();
    folders.push(&to.root);
    folders.sort();
    folders.dedup();
    for folder in folders {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && name.contains(".part-") {
                let path = entry.path();
                let _ = fs::remove_file(&path).or_else(|_| fs::remove_dir_all(&path));
            }
        }
    }
    let mut copied = 0;
    for (source, dest) in files {
        if source.is_file() && !dest.exists() {
            copy_checked(&source, &dest)?;
            copied += 1;
        }
    }
    // The server last: its folder is whole or absent, and `choose` takes it as the sign.
    let (server, target) = (from.server(), to.server());
    let (Some(source), Some(dest)) = (server.parent(), target.parent()) else {
        return Ok(copied);
    };
    if server.is_file() && !dest.exists() {
        let part = part_of(dest);
        let result = copy_tree(source, &part, &mut copied).and_then(|()| fs::rename(&part, dest));
        if result.is_err() {
            // A half copy is worth nothing; the next start tries again.
            let _ = fs::remove_dir_all(&part);
        }
        result?;
    }
    Ok(copied)
}

/// A unique sibling name to copy into before the real name is taken.
fn part_of(dest: &Path) -> PathBuf {
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let call = CALLS.fetch_add(1, Ordering::Relaxed);
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    dest.with_file_name(format!(".{name}.part-{}-{call}", std::process::id()))
}

fn copy_checked(source: &Path, dest: &Path) -> io::Result<()> {
    if let Some(folder) = dest.parent() {
        fs::create_dir_all(folder)?;
    }
    let part = part_of(dest);
    let result = copy_file(source, &part).and_then(|()| fs::rename(&part, dest));
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

fn copy_file(source: &Path, dest: &Path) -> io::Result<()> {
    fs::copy(source, dest)?;
    same(source, dest)
}

/// Reads both files back: the same size and SHA-256, or an error.
fn same(source: &Path, dest: &Path) -> io::Result<()> {
    let (a, b) = (fs::metadata(source)?.len(), fs::metadata(dest)?.len());
    let digest = |path: &Path| nyx_voice::model::digest(&mut File::open(path)?);
    if a != b || digest(source)? != digest(dest)? {
        return Err(io::Error::other(format!(
            "kopya kaynağıyla uyuşmuyor: {}",
            source.display()
        )));
    }
    Ok(())
}

/// Copies a folder's files and subfolders; links are skipped, as nothing the server needs is one.
fn copy_tree(source: &Path, dest: &Path, copied: &mut usize) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = dest.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target, copied)?;
        } else if kind.is_file() {
            copy_file(&entry.path(), &target)?;
            *copied += 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("nyx-tts-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("temp dir");
        root
    }

    fn put(path: &Path, bytes: &[u8]) {
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, bytes).expect("write");
    }

    /// A bench folder with the server, the Q8 model, Nyx's reference and one Pocket voice.
    fn bench_with_some(local: &Path) -> Paths {
        let from = bench(local);
        put(&from.server(), b"server");
        put(
            &from.server().with_file_name("ggml-cuda.dll"),
            b"dll".as_slice(),
        );
        put(
            &from
                .server()
                .parent()
                .expect("bin")
                .join(r"model_specs\voxcpm2.json"),
            b"{}",
        );
        put(&from.model(crate::Model::VoxQ8), b"q8");
        put(&from.reference("designB_ref.wav"), b"wav");
        put(&from.reference("designB_ref.txt"), b"text");
        put(
            &from.root.join(
                r"pocket\hf\hub\models--wite-tech--pocket-tts-turkish\snapshots\abc\voices\female_1.wav",
            ),
            b"f1",
        );
        put(&from.root.join(r"refs\unused.wav"), b"not in the catalogue");
        from
    }

    #[test]
    fn the_bench_is_used_until_the_copy_brings_the_server() {
        let local = temp("choose");
        assert!(!choose(&local).bench, "nothing anywhere: the new folder");
        bench_with_some(&local);
        assert!(choose(&local).bench);
        assert_eq!(migrate(&local).expect("copy"), 7);
        assert!(!choose(&local).bench);
        fs::remove_dir_all(&local).expect("cleanup");
    }

    #[test]
    fn only_catalogue_files_are_copied_and_the_bench_stays() {
        let local = temp("migrate");
        let from = bench_with_some(&local);
        let to = models(&local);
        // A file already in place is kept, never overwritten.
        put(&to.reference("designB_ref.txt"), b"mine");
        assert_eq!(migrate(&local).expect("copy"), 6);
        assert_eq!(fs::read(to.server()).expect("server"), b"server");
        assert!(to.server().with_file_name("ggml-cuda.dll").is_file());
        assert!(
            to.server()
                .parent()
                .expect("bin")
                .join(r"model_specs\voxcpm2.json")
                .is_file()
        );
        assert_eq!(fs::read(to.model(crate::Model::VoxQ8)).expect("q8"), b"q8");
        assert_eq!(
            fs::read(to.reference("designB_ref.wav")).expect("wav"),
            b"wav"
        );
        assert_eq!(
            fs::read(to.reference("designB_ref.txt")).expect("txt"),
            b"mine"
        );
        assert_eq!(
            fs::read(to.pocket_voice("female_1.wav").expect("voice")).expect("f1"),
            b"f1"
        );
        assert!(!to.reference("unused.wav").exists());
        assert!(
            !to.model(crate::Model::VoxQ4).exists(),
            "missing stays missing"
        );
        // The bench is untouched and no part files are left.
        assert!(from.server().is_file() && from.reference("unused.wav").is_file());
        let parts = |dir: &Path| {
            fs::read_dir(dir)
                .expect("listing")
                .flatten()
                .filter(|e| e.file_name().to_string_lossy().contains(".part-"))
                .count()
        };
        assert_eq!(parts(&to.root) + parts(&to.root.join("refs")), 0);
        // Leftovers of a copy cut off are swept on the next run.
        put(&to.root.join(r"refs\.x.wav.part-1-2"), b"half");
        fs::create_dir_all(to.root.join(".audiocpp.part-1-3")).expect("half folder");
        assert_eq!(migrate(&local).expect("sweep"), 0);
        assert_eq!(parts(&to.root) + parts(&to.root.join("refs")), 0);
        // Once done, nothing more is copied.
        assert_eq!(migrate(&local).expect("again"), 0);
        fs::remove_dir_all(&local).expect("cleanup");
    }

    #[test]
    fn a_copy_that_differs_from_its_source_is_refused() {
        let root = temp("verify");
        let source = root.join("a.bin");
        let dest = root.join("b.bin");
        put(&source, b"one");
        copy_file(&source, &dest).expect("same bytes");
        // Same size, other bytes: only the digest tells.
        fs::write(&dest, b"two").expect("tamper");
        assert!(same(&source, &dest).is_err());
        fs::write(&dest, b"longer").expect("tamper");
        assert!(same(&source, &dest).is_err());
        fs::remove_dir_all(&root).expect("cleanup");
    }
}
