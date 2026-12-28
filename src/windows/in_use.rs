//! What programs are using.

use std::path::Path;

use super::{api, delete};
use crate::scan;

/// Windows can tell for each file at any time, so there is nothing to remember.
#[derive(Debug, Default)]
pub struct InUse(());

impl InUse {
    pub fn now() -> InUse {
        InUse(())
    }

    /// Whether a program uses this file. Always no: deleting it fails if so.
    pub fn has(&self, _: &Path) -> bool {
        false
    }

    /// Whether any program uses a file in this folder. `check` can end the search early.
    pub fn any_below<E>(
        &self,
        folder: &Path,
        check: impl Fn() -> Result<(), E>,
    ) -> Result<bool, E> {
        let mut pending = vec![folder.to_owned()];
        let mut unclear = Vec::new();
        while let Some(folder) = pending.pop() {
            let Ok(listing) = scan::list(&folder) else { continue };
            for file in listing.files {
                check()?;
                let path = folder.join(file.name);
                match delete::is_in_use(&path) {
                    Some(true) => return Ok(true),
                    Some(false) => {}
                    None => unclear.push(path),
                }
            }
            pending.extend(listing.folders.into_iter().map(|entry| folder.join(entry.name)));
        }
        Ok(api::any_in_use(&unclear))
    }
}
