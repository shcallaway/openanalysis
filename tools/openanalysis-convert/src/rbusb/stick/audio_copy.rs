//! Verified, cancellable audio publication. A partial copy must never occupy the
//! final filename and be mistaken for reusable audio on the next export.
use super::audio_staging;
use crate::rbusb::error::RbError;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

const CHUNK: usize = 64 * 1024;
type Cancel<'a> = &'a (dyn Fn() -> bool + Sync);

fn io(error: std::io::Error) -> RbError {
    RbError::Io(format!("audio copy: {error}"))
}

fn regular(path: &Path) -> Result<Option<u64>, RbError> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !m.file_type().is_symlink() => Ok(Some(m.len())),
        Ok(_) => Err(RbError::Io(format!(
            "audio copy requires a regular file: {}",
            path.display()
        ))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(e)),
    }
}

fn transfer(
    mut input: File,
    mut output: Option<&mut dyn Write>,
    cancelled: Cancel<'_>,
) -> Result<([u8; 32], u64), RbError> {
    let mut hash = Sha256::new();
    let mut total = 0;
    let mut buffer = [0; CHUNK];
    loop {
        super::check_cancelled(cancelled)?;
        let n = input.read(&mut buffer).map_err(io)?;
        if n == 0 {
            break;
        }
        if let Some(file) = &mut output {
            file.write_all(&buffer[..n]).map_err(io)?;
        }
        hash.update(&buffer[..n]);
        total += n as u64;
    }
    Ok((hash.finalize().into(), total))
}

fn fingerprint(path: &Path, cancelled: Cancel<'_>) -> Result<([u8; 32], u64), RbError> {
    transfer(File::open(path).map_err(io)?, None, cancelled)
}

pub(super) fn copy_verified(
    source: &Path,
    destination: &Path,
    staging_parent: &Path,
    cancelled: Cancel<'_>,
) -> Result<u32, RbError> {
    copy_verified_with(
        source,
        destination,
        staging_parent,
        cancelled,
        |input, output| transfer(input, Some(output), cancelled),
    )
}

fn copy_verified_with(
    source: &Path,
    destination: &Path,
    staging_parent: &Path,
    cancelled: Cancel<'_>,
    copy: impl FnOnce(File, &mut File) -> Result<([u8; 32], u64), RbError>,
) -> Result<u32, RbError> {
    super::check_cancelled(cancelled)?;
    // A common on-device parent also recovers work for renamed/removed tracks,
    // rather than leaving old copies behind in their previous artist folders.
    audio_staging::recover(staging_parent).map_err(io)?;
    let size = regular(source)?.ok_or_else(|| RbError::Io("audio source is missing".into()))?;
    let size32 = u32::try_from(size)
        .map_err(|_| RbError::Invalid("audio file exceeds device size limit".into()))?;
    let expected = fingerprint(source, cancelled)?;
    if expected.1 != size {
        return Err(RbError::Io("audio source changed during export".into()));
    }
    if regular(destination)? == Some(size) && fingerprint(destination, cancelled)? == expected {
        // Do not trust the intake hash: in-place metadata writes can change it.
        if fingerprint(source, cancelled)? != expected {
            return Err(RbError::Io("audio source changed during export".into()));
        }
        return Ok(size32);
    }
    let (staged, mut output) = audio_staging::Staged::create(staging_parent).map_err(io)?;
    let copied = copy(File::open(source).map_err(io)?, &mut output)?;
    output.sync_all().map_err(io)?;
    drop(output);
    if copied != expected
        || fingerprint(source, cancelled)? != expected
        || fingerprint(&staged.path, cancelled)? != expected
    {
        return Err(RbError::Io(
            "audio source or staged copy changed during export".into(),
        ));
    }
    super::check_cancelled(cancelled)?;
    regular(destination)?; // Refuse a substituted directory or symlink.
    std::fs::rename(&staged.path, destination).map_err(io)?;
    staged.finish().map_err(io)?;
    Ok(size32)
}
