//! Keep one durable ID for an open command that has no answer yet.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use hall_core::integrity::request_sum;
use rustix::fs::{CWD, OFlags, RenameFlags, renameat_with};
use rustix::io::Errno;

use crate::host::{Error, Home, check_store_path};

const ID_LEN: usize = 64;

pub struct Open {
    file: File,
    path: PathBuf,
    pub id: String,
}

impl Open {
    pub fn hold(home: &Home, bytes: &[u8]) -> Result<Self, Error> {
        if !check_store_path(home.dir(), true, home.owner())? {
            return Err(Error::RequestFile);
        }
        let path = home
            .dir()
            .join(format!(".open-{}", hex(&request_sum(bytes))));
        if check_store_path(&path, false, home.owner())? {
            return Self::read(path);
        }
        let id = new_id()?;
        let stage = home.dir().join(format!(".request-{}", new_id()?));
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&stage)
            .map_err(|_| Error::RequestFile)?;
        let ready = (|| {
            check_store_path(&stage, false, home.owner())?
                .then_some(())
                .ok_or(Error::RequestFile)?;
            file.try_lock().map_err(|_| Error::RequestFile)?;
            file.write_all(id.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(|_| Error::RequestFile)
        })();
        if let Err(error) = ready {
            return remove(&stage).and(Err(error));
        }
        match renameat_with(CWD, &stage, CWD, &path, RenameFlags::NOREPLACE) {
            Ok(()) => {
                sync_dir(&path)?;
                Ok(Self { file, path, id })
            }
            Err(Errno::EXIST) => {
                remove(&stage)?;
                if !check_store_path(&path, false, home.owner())? {
                    return Err(Error::RequestFile);
                }
                Self::read(path)
            }
            Err(_) => remove(&stage).and(Err(Error::RequestFile)),
        }
    }

    fn read(path: PathBuf) -> Result<Self, Error> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(&path)
            .map_err(|_| Error::RequestFile)?;
        file.try_lock().map_err(|_| Error::RequestFile)?;
        check_identity(&file, &path)?;
        let mut id = String::new();
        (&file)
            .take(ID_LEN as u64 + 1)
            .read_to_string(&mut id)
            .map_err(|_| Error::RequestFile)?;
        if id.len() != ID_LEN
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        {
            // A partial file might name a saved act. Never replace it with a new ID.
            return Err(Error::RequestFile);
        }
        sync_dir(&path)?;
        Ok(Self { file, path, id })
    }

    pub fn remove(self) -> Result<(), Error> {
        check_identity(&self.file, &self.path)?;
        remove(&self.path)?;
        sync_dir(&self.path)
    }
}

pub fn new_id() -> Result<String, Error> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes).map_err(|_| Error::RequestFile)?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|&byte| {
            [
                char::from(HEX[usize::from(byte >> 4)]),
                char::from(HEX[usize::from(byte & 15)]),
            ]
        })
        .collect()
}

fn check_identity(file: &File, path: &Path) -> Result<(), Error> {
    let own = file.metadata().map_err(|_| Error::RequestFile)?;
    let named = fs::symlink_metadata(path).map_err(|_| Error::RequestFile)?;
    if own.dev() != named.dev() || own.ino() != named.ino() || own.nlink() != 1 {
        return Err(Error::RequestFile);
    }
    Ok(())
}

fn sync_dir(path: &Path) -> Result<(), Error> {
    let parent = path.parent().ok_or(Error::RequestFile)?;
    File::open(parent)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| Error::RequestFile)
}

fn remove(path: &Path) -> Result<(), Error> {
    fs::remove_file(path).map_err(|_| Error::RequestFile)
}
