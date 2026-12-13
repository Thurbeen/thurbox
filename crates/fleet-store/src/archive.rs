use std::io::Read;

use fleet_api::archive::{self, Archived, Archiving, Entry, Record, Written};

use super::*;

const SUFFIX: &str = ".json.zst";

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
    ) -> Result<Archived, StoreError> {
        let _guard = self.lock()?;
        self.check_lease(lease)?;
        if self.archiving == Archiving::Off {
            return Ok(Archived {
                written: Written::Off,
                not_pruned: Vec::new(),
            });
        }
        let meta = &record.task.metadata;
        validate_name(&meta.name)?;
        validate_name(&meta.uid)?;
        let month = archive::month_of(meta.deletion_timestamp.unwrap_or(record.archived_at));
        let dir = self.archive_dir().join(&month);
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
        let not_pruned = match self.archiving {
            Archiving::KeepFor(kept) => self
                .prune_months_before(&archive::month_of(self.now().saturating_sub(kept)), &month),
            Archiving::Off | Archiving::KeepForever => Vec::new(),
        };
        let written = if created {
            Written::New
        } else {
            Written::Already
        };
        Ok(Archived {
            written,
            not_pruned,
        })
    }

    fn prune_months_before(&self, oldest_kept: &str, written: &str) -> Vec<String> {
        let root = self.archive_dir();
        let months = match fs::read_dir(&root) {
            Ok(months) => months,
            Err(e) => return vec![format!("{}: {e}", root.display())],
        };
        let mut not_pruned = Vec::new();
        for month in months.flatten() {
            let name = month.file_name().to_string_lossy().into_owned();
            if is_month(&name)
                && name.as_str() < oldest_kept
                && name != written
                && let Err(e) = fs::remove_dir_all(month.path())
            {
                not_pruned.push(format!("{}: {e}", month.path().display()));
            }
        }
        not_pruned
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
                entries.push(Entry {
                    name: name.to_string(),
                    uid: uid.to_string(),
                    month: month_name.clone(),
                    file: file.path().display().to_string(),
                });
            }
        }
        entries.sort_by(|a, b| (&a.month, &a.name, &a.uid).cmp(&(&b.month, &b.name, &b.uid)));
        Ok(entries)
    }

    pub(super) fn read_archive(&self, name_or_uid: &str) -> Result<Option<Record>, StoreError> {
        let in_file = archive::name_in_file(name_or_uid);
        let mut matches: Vec<Entry> = self
            .archive_entries()?
            .into_iter()
            .filter(|e| e.uid == name_or_uid || e.name == in_file)
            .collect();
        matches.sort_by(|a, b| b.month.cmp(&a.month));
        let mut newest: Option<Record> = None;
        for (i, entry) in matches.iter().enumerate() {
            if newest.is_some() && matches[i - 1].month != entry.month {
                break;
            }
            let record = read_record(Path::new(&entry.file))?;
            let meta = &record.task.metadata;
            if meta.uid != name_or_uid && meta.name != name_or_uid {
                continue;
            }
            if newest
                .as_ref()
                .is_none_or(|n| record.archived_at >= n.archived_at)
            {
                newest = Some(record);
            }
        }
        Ok(newest)
    }
}

fn read_record(path: &Path) -> Result<Record, StoreError> {
    let file = fs::File::open(path).map_err(|e| io_failure(path, e))?;
    let mut decoder = ruzstd::decoding::StreamingDecoder::new(file)
        .map_err(|e| StoreError::Unknown(format!("{}: {e}", path.display())))?;
    let mut json = Vec::new();
    decoder
        .read_to_end(&mut json)
        .map_err(|e| io_failure(path, e))?;
    serde_json::from_slice(&json)
        .map_err(|e| StoreError::Unknown(format!("corrupt {}: {e}", path.display())))
}

fn is_month(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() == 7
        && b[4] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || c.is_ascii_digit())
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
