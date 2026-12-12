use std::io::Read;

use fleet_api::archive::{self, Archiving, Entry, Record, Written};

use super::*;

const SUFFIX: &str = ".json.zst";
const RECORD_CAP: u64 = 64 * 1024 * 1024;

impl FileStore {
    pub fn with_archiving(mut self, archiving: Archiving) -> Self {
        self.archiving = archiving;
        self
    }

    fn archive_dir(&self) -> PathBuf {
        self.root.join("archive")
    }

    pub(super) fn write_archive(
        &self,
        record: &Record,
        lease: &LeaseToken,
    ) -> Result<Written, StoreError> {
        let _guard = self.lock()?;
        self.check_lease(lease)?;
        let Archiving::KeepFor(kept) = self.archiving else {
            return Ok(Written::Off);
        };
        let meta = &record.task.metadata;
        validate_name(&meta.name)?;
        validate_name(&meta.uid)?;
        let deleted = meta.deletion_timestamp.unwrap_or(record.archived_at);
        let dir = self.archive_dir().join(archive::month_of(deleted));
        for d in [self.archive_dir(), dir.clone()] {
            private_dir(&d)?;
        }
        let json = serde_json::to_vec(record).map_err(|e| StoreError::Invalid(e.to_string()))?;
        let bytes = ruzstd::encoding::compress_to_vec(
            json.as_slice(),
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        let path = dir.join(archive::file_name(&meta.name, &meta.uid));
        let created = durable::create_exclusive(&self.tmp_dir(), &path, &bytes)
            .map_err(|e| io_failure(&path, e))?;
        self.prune_archive(self.now().saturating_sub(kept));
        Ok(if created {
            Written::New
        } else {
            Written::Already
        })
    }

    fn prune_archive(&self, before: Millis) {
        let Ok(entries) = self.archive_entries() else {
            return;
        };
        for e in entries.iter().filter(|e| e.archived_at < before) {
            let _ = durable::remove(Path::new(&e.file));
        }
        if let Ok(months) = fs::read_dir(self.archive_dir()) {
            for month in months.flatten() {
                let _ = fs::remove_dir(month.path());
            }
        }
    }

    pub(super) fn archive_entries(&self) -> Result<Vec<Entry>, StoreError> {
        let root = self.archive_dir();
        let months = match fs::read_dir(&root) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_failure(&root, e)),
        };
        let mut entries = Vec::new();
        for month in months {
            let month = month.map_err(|e| io_failure(&root, e))?;
            let month_name = month.file_name().to_string_lossy().into_owned();
            let Ok(files) = fs::read_dir(month.path()) else {
                continue;
            };
            for file in files.flatten() {
                let file_name = file.file_name().to_string_lossy().into_owned();
                let Some((name, uid)) = file_name
                    .strip_suffix(SUFFIX)
                    .and_then(|stem| stem.rsplit_once('.'))
                else {
                    continue;
                };
                let archived_at = file
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
                entries.push(Entry {
                    name: name.to_string(),
                    uid: uid.to_string(),
                    month: month_name.clone(),
                    file: file.path().display().to_string(),
                    archived_at,
                });
            }
        }
        entries.sort_by(|a, b| (a.archived_at, &a.name).cmp(&(b.archived_at, &b.name)));
        Ok(entries)
    }

    pub(super) fn read_archive(&self, name_or_uid: &str) -> Result<Option<Record>, StoreError> {
        let Some(entry) = self
            .archive_entries()?
            .into_iter()
            .rev()
            .find(|e| e.uid == name_or_uid || e.name == name_or_uid)
        else {
            return Ok(None);
        };
        let path = Path::new(&entry.file);
        let file = fs::File::open(path).map_err(|e| io_failure(path, e))?;
        let mut decoder = ruzstd::decoding::StreamingDecoder::new(file)
            .map_err(|e| StoreError::Unknown(format!("{}: {e}", path.display())))?;
        let mut json = Vec::new();
        (&mut decoder)
            .take(RECORD_CAP)
            .read_to_end(&mut json)
            .map_err(|e| io_failure(path, e))?;
        serde_json::from_slice(&json)
            .map(Some)
            .map_err(|e| StoreError::Unknown(format!("corrupt {}: {e}", path.display())))
    }
}

fn private_dir(dir: &Path) -> Result<(), StoreError> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let mut builder = builder;
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(io_failure(dir, e)),
    }
}
