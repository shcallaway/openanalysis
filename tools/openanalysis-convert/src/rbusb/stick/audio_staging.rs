//! Owned audio-copy staging. A process lock prevents cleanup of active copies;
//! a bounded marker and inode/handle checks distinguish our abandoned work from
//! unrelated paths. Old unmarked `.part` files are deliberately never swept.
use same_file::Handle;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};

const PREFIX: &str = ".openanalysis-copy-";
const OWNER: &str = "owner.json";
const PAYLOAD: &str = "audio.part";
const MAGIC: &str = "OpenAnalysis audio staging v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CreationCheckpoint {
    DirectoryCreated,
    OwnerLocked,
    MarkerPartial,
    MarkerSynced,
    PayloadCreated,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    format: String,
    directory: String,
}

fn regular(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() {
        return Err(io::Error::other("staging path is not a regular file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.nlink() != 1 {
            return Err(io::Error::other("staging path is hard linked"));
        }
    }
    Ok(())
}

pub(super) struct Staged {
    directory: PathBuf,
    identity: Handle,
    owner_identity: Handle,
    // Keep this descriptor alive through cleanup; never unlink an active lock.
    _owner: File,
    cleanup: bool,
    pub(super) path: PathBuf,
}

// Until the owner file exists there is no Staged guard. On an ordinary setup
// error, remove only the exact empty directory we just created. A replacement
// directory, symlink or unexpected entry must survive; never recurse here.
struct EmptyDirectory<'a> {
    path: &'a Path,
    identity: &'a Handle,
    armed: bool,
}

impl Drop for EmptyDirectory<'_> {
    fn drop(&mut self) {
        if self.armed
            && fs::symlink_metadata(self.path).is_ok_and(|m| m.is_dir())
            && Handle::from_path(self.path).is_ok_and(|h| &h == self.identity)
        {
            let _ = fs::remove_dir(self.path);
        }
    }
}

impl Staged {
    pub(super) fn create(parent: &Path) -> io::Result<(Self, File)> {
        Self::create_checked(parent, |_, _| Ok(()))
    }

    fn create_checked(
        parent: &Path,
        mut checkpoint: impl FnMut(CreationCheckpoint, &Path) -> io::Result<()>,
    ) -> io::Result<(Self, File)> {
        let name = format!("{PREFIX}{}", uuid::Uuid::new_v4());
        let directory = parent.join(&name);
        fs::create_dir(&directory)?;
        let identity = Handle::from_path(&directory)?;
        let mut empty = EmptyDirectory {
            path: &directory,
            identity: &identity,
            armed: true,
        };
        checkpoint(CreationCheckpoint::DirectoryCreated, &directory)?;
        let mut owner = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(directory.join(OWNER))?;
        empty.armed = false;
        drop(empty);
        owner.lock()?;
        let staged = Self {
            path: directory.join(PAYLOAD),
            directory,
            identity,
            owner_identity: Handle::from_file(owner.try_clone()?)?,
            _owner: owner.try_clone()?,
            cleanup: true,
        };
        checkpoint(CreationCheckpoint::OwnerLocked, &staged.directory)?;
        // No audio bytes are created before durable ownership. A process exit
        // during initialization can leave an unrecognized, tiny directory; it
        // cannot leave an unowned track-sized copy that cleanup would guess at.
        let marker = serde_json::to_vec(&Marker {
            format: MAGIC.into(),
            directory: name,
        })?;
        let middle = marker.len() / 2;
        owner.write_all(&marker[..middle])?;
        checkpoint(CreationCheckpoint::MarkerPartial, &staged.directory)?;
        owner.write_all(&marker[middle..])?;
        owner.sync_all()?;
        checkpoint(CreationCheckpoint::MarkerSynced, &staged.directory)?;
        let output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged.path)?;
        checkpoint(CreationCheckpoint::PayloadCreated, &staged.directory)?;
        Ok((staged, output))
    }

    fn unchanged(&self) -> io::Result<()> {
        if !fs::symlink_metadata(&self.directory)?.is_dir()
            || Handle::from_path(&self.directory)? != self.identity
        {
            return Err(io::Error::other("staging directory was replaced"));
        }
        let owner = self.directory.join(OWNER);
        regular(&owner)?;
        if Handle::from_path(owner)? != self.owner_identity {
            return Err(io::Error::other("staging ownership file was replaced"));
        }
        Ok(())
    }

    fn clean(&self) -> io::Result<()> {
        self.unchanged()?;
        // Never recursively remove a directory, or delete unexpected entries.
        for entry in fs::read_dir(&self.directory)? {
            let entry = entry?;
            if entry.file_name() != OWNER && entry.file_name() != PAYLOAD {
                return Err(io::Error::other(format!(
                    "unexpected file {} in staging directory",
                    entry.path().display()
                )));
            }
        }
        match regular(&self.path) {
            Ok(()) => fs::remove_file(&self.path)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.unchanged()?;
        fs::remove_file(self.directory.join(OWNER))?;
        fs::remove_dir(&self.directory)
    }

    pub(super) fn finish(self) -> io::Result<()> {
        self.clean()
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if self.cleanup {
            let _ = self.clean();
        }
    }
}

/// Reclaim only recognized, unlocked directories in this exact audio parent.
/// Unknown/legacy paths and active copies are not errors and are not touched.
pub(super) fn recover(parent: &Path) -> io::Result<()> {
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(id) = name.strip_prefix(PREFIX) else {
            continue;
        };
        if uuid::Uuid::parse_str(id).is_err() || !entry.file_type()?.is_dir() {
            continue;
        }
        let directory = entry.path();
        // Another recovery worker may already have reclaimed this directory.
        let Some(staged) = claim(&directory, name)? else {
            continue;
        };
        // A leftover that cannot be reclaimed (a stray file inside it) is
        // not this export's problem: leave it, say so, and carry on.
        if let Err(e) = staged.clean() {
            eprintln!(
                "export: leftover staging dir {} not reclaimed: {e}",
                directory.display()
            );
        }
    }
    Ok(())
}

fn claim(directory: &Path, name: &str) -> io::Result<Option<Staged>> {
    // Invalid ownership is not permission to delete. In particular, initialization
    // interrupted before its marker completes must remain untouched.
    let try_claim = || -> io::Result<Option<Staged>> {
        let identity = Handle::from_path(directory)?;
        let owner_path = directory.join(OWNER);
        if regular(&owner_path).is_err() {
            return Ok(None);
        }
        let mut owner = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&owner_path)?;
        match owner.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e),
        }
        let mut bytes = Vec::new();
        owner.rewind()?;
        (&mut owner).take(1025).read_to_end(&mut bytes)?;
        if bytes.len() > 1024 {
            return Ok(None);
        }
        let Ok(marker) = serde_json::from_slice::<Marker>(&bytes) else {
            return Ok(None);
        };
        if marker.format != MAGIC || marker.directory != name {
            return Ok(None);
        }
        let mut staged = Staged {
            directory: directory.into(),
            identity,
            owner_identity: Handle::from_file(owner.try_clone()?)?,
            _owner: owner,
            path: directory.join(PAYLOAD),
            cleanup: false,
        };
        // Before returning an owning guard, validate every path. A failed claim
        // must not trigger its Drop cleanup.
        staged.unchanged()?;
        staged.cleanup = true;
        Ok(Some(staged))
    };
    match try_claim() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other,
    }
}
