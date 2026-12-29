//! One sequential scan per connection. The library owns the write lock and
//! drops this scan before publishing a different selection.
use super::{Catalog, INVALID, Library};
use crate::gui_frames::MAX_CATALOG_RESPONSE;
use ekdys_core::{Manifest, encoding::encode_hex};
use ring::digest::{Context, SHA256};
use serde_json::{Value, json};
use std::{collections::HashSet, vec::IntoIter};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListCursor {
    snapshot: String,
    offset: usize,
}

pub(super) struct Listing {
    snapshot: String,
    total: usize,
    packages: IntoIter<String>,
    names: HashSet<String>,
    next: Option<Value>,
    cleanup_pending: bool,
}

impl Library {
    pub(crate) fn list(
        &self,
        sequence: u64,
        cursor: Option<ListCursor>,
    ) -> Result<Value, &'static str> {
        let current = self.listing.take();
        let mut listing = match cursor {
            None => Listing::start(self.reconcile()?, self.cleanup_pending.get()),
            Some(cursor) => current
                .filter(|scan| {
                    cursor.snapshot == scan.snapshot
                        && cursor.offset == scan.offset()
                        && scan.cleanup_pending == self.cleanup_pending.get()
                })
                .ok_or(INVALID)?,
        };
        let page = listing.page(sequence, |digest| self.selected_manifest(digest))?;
        if listing.next.is_some() {
            self.listing.set(Some(listing));
        }
        Ok(page)
    }
}

impl Listing {
    fn start(catalog: Catalog, cleanup_pending: bool) -> Self {
        let mut hash = Context::new(&SHA256);
        for digest in &catalog.packages {
            hash.update(digest.as_bytes());
        }
        Self {
            snapshot: encode_hex(hash.finish().as_ref()),
            total: catalog.packages.len(),
            packages: catalog.packages.into_iter(),
            names: HashSet::new(),
            next: None,
            cleanup_pending,
        }
    }

    fn offset(&self) -> usize {
        self.total - self.packages.len() - usize::from(self.next.is_some())
    }

    fn page(
        &mut self,
        sequence: u64,
        mut read: impl FnMut(&str) -> Result<Manifest, &'static str>,
    ) -> Result<Value, &'static str> {
        let mut page = json!({
            "sequence": sequence, "status": "plugin_list", "snapshot": self.snapshot,
            "offset": self.offset(), "total": self.total, "plugins": [],
        });
        if self.cleanup_pending {
            page["cleanupPending"] = true.into();
        }
        // Measure the actual envelope and reuse one encoding buffer per row.
        let mut encoded = serde_json::to_vec(&page).map_err(|_| INVALID)?;
        let mut bytes = encoded.len();
        let mut rows = Vec::new();
        loop {
            let row = if let Some(row) = self.next.take() {
                row
            } else if let Some(digest) = self.packages.next() {
                let manifest = read(&digest)?;
                if !self.names.insert(manifest.name.clone()) {
                    return Err(INVALID);
                }
                plugin_row(&digest, &manifest)
            } else {
                break;
            };
            encoded.clear();
            serde_json::to_writer(&mut encoded, &row).map_err(|_| INVALID)?;
            bytes += encoded.len() + usize::from(!rows.is_empty());
            if bytes > MAX_CATALOG_RESPONSE {
                if rows.is_empty() {
                    return Err("gui_output_too_large");
                }
                self.next = Some(row);
                break;
            }
            rows.push(row);
        }
        page["plugins"] = Value::Array(rows);
        Ok(page)
    }
}

fn plugin_row(digest: &str, manifest: &Manifest) -> Value {
    let can_enable = crate::host::widget::supports_widget(manifest);
    let mut row = json!({
        "name": manifest.name, "version": manifest.version, "sha256": digest,
        "canEnable": can_enable,
        "navigationLabel": manifest.navigation_label().filter(|_| can_enable),
        "navigationLabels": manifest.navigation_labels().filter(|_| can_enable),
        "badgeOrder": manifest.navigation_badge_order().filter(|_| can_enable),
        "serverConnection": manifest.has_server_connection(),
    });
    if ekdys_package::declares_logo(manifest) {
        row["hasLogo"] = true.into();
    }
    row
}

#[cfg(test)]
mod tests;
